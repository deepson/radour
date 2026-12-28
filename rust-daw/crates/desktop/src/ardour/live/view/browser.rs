// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-03. Rows are indexed by object identity, never by title, track or frame.
//! Match Ardour's whole-file vs active-playlist split. Only visible rows
//! are materialised as GPUI elements. Transport ticks reuse the index.
use super::*;
use daw_control::engine::{AudioRegion, Music};
use serde::{Deserialize, Serialize};
use std::{cell::OnceCell, cmp::Ordering, sync::Weak};
mod index;
use index::Index;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Tab {
    Tracks,
    Sources,
    #[default]
    Regions,
    Groups,
    Markers,
}
const TABS: [Tab; 5] = [
    Tab::Tracks,
    Tab::Sources,
    Tab::Regions,
    Tab::Groups,
    Tab::Markers,
];
impl Tab {
    fn title(self) -> &'static str {
        match self {
            Self::Tracks => crate::tr("Дорожки и шины"),
            Self::Sources => crate::tr("Источники"),
            Self::Regions => crate::tr("Области"),
            Self::Groups => crate::tr("Группы дорожек и шин"),
            Self::Markers => crate::tr("Области и маркеры"),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sort {
    #[default]
    Default,
    Name,
    Channels,
    Effects,
    Tags,
    Position,
    Length,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    page: Tab,
    order: Sort,
    descending: bool,
}
impl Config {
    fn key(self) -> Sort {
        if self.order != Sort::Default {
            return self.order;
        }
        match self.page {
            Tab::Tracks | Tab::Groups => Sort::Default,
            Tab::Sources | Tab::Regions => Sort::Name,
            Tab::Markers => Sort::Position,
        }
    }
}
#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Kind {
    #[default]
    Audio,
    Midi,
    Parent,
    Track,
    Group,
    Marker,
    Range,
}
#[derive(Clone, Default)]
struct Row {
    kind: Kind,
    id: SharedString,
    name: SharedString,
    route: SharedString,
    info: SharedString,
    tags: SharedString,
    channels: usize,
    effects: usize,
    at: i64,
    len: i64,
    index: usize,
    display: OnceCell<Box<DisplayText>>,
}
#[derive(Default)]
pub(super) struct Browser {
    scroll: UniformListScrollHandle,
    query: String,
    typing: bool,
    anchor: Option<String>,
    focus: Option<String>,
    key: Option<SnapshotKey>,
    rows: Index,
    revealed: Option<(SharedString, usize)>,
}
// Only format values that actually appeared on screen. The text belongs
// to one immutable row in a session with a fixed sample rate.
#[derive(Clone, Default)]
struct DisplayText {
    channels: OnceCell<SharedString>,
    effects: OnceCell<SharedString>,
    position: OnceCell<SharedString>,
    length: OnceCell<SharedString>,
    material: OnceCell<SharedString>,
}

impl Row {
    fn display(&self) -> &DisplayText {
        self.display.get_or_init(Box::default)
    }

    fn text(&self, key: Sort, rate: u32) -> SharedString {
        match key {
            Sort::Name => self.name.clone(),
            Sort::Tags => self.tags.clone(),
            Sort::Default => self.info.clone(),
            Sort::Channels => self
                .display()
                .channels
                .get_or_init(|| self.channels.to_string().into())
                .clone(),
            Sort::Effects => self
                .display()
                .effects
                .get_or_init(|| self.effects.to_string().into())
                .clone(),
            Sort::Position => self
                .display()
                .position
                .get_or_init(|| clock(self.at.max(0) as u64, rate).into())
                .clone(),
            Sort::Length if self.kind == Kind::Marker => SharedString::default(),
            Sort::Length => self
                .display()
                .length
                .get_or_init(|| clock(self.len.max(0) as u64, rate).into())
                .clone(),
        }
    }

    fn material_id(&self) -> SharedString {
        self.display()
            .material
            .get_or_init(|| format!("material-{}", self.id).into())
            .clone()
    }
}

#[derive(Clone)]
pub(super) struct Material {
    id: SharedString,
    name: SharedString,
    len: i64,
}
impl Render for Material {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        field(self.name.clone())
            .px_2()
            .max_w(px(256.))
            .bg(rgb(0x39778e))
            .truncate()
    }
}
fn natural(a: &str, b: &str) -> Ordering {
    // Match native signed-byte ordering (e.g. Cyrillic before ASCII). UTF-8
    // continuation bytes are all negative and preserve code point order.
    fn number(bytes: &[u8]) -> (&[u8], usize) {
        let digits = bytes.iter().take_while(|d| d.is_ascii_digit()).count();
        let zeros = bytes[..digits].iter().take_while(|&&d| d == b'0').count();
        (&bytes[zeros..digits], digits)
    }
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let (n, ia) = number(a);
            let (m, ib) = number(b);
            let cmp = n.len().cmp(&m.len()).then(n.cmp(m)).then(ia.cmp(&ib));
            if cmp != Ordering::Equal {
                return cmp;
            }
            (a, b) = (&a[ia..], &b[ib..]);
        } else {
            if x != y {
                return (x as i8).cmp(&(y as i8));
            }
            (a, b) = (&a[1..], &b[1..]);
        }
    }
    a.len().cmp(&b.len())
}
fn rows(s: &State, c: Config) -> Vec<Row> {
    let m = &s.music;
    let mut list = Vec::with_capacity(match c.page {
        Tab::Regions => s.regions.len() + m.clips.len(),
        Tab::Sources => s.shapes.parents.len(),
        Tab::Tracks => m.console.len(),
        Tab::Groups => m.groups.len(),
        Tab::Markers => m.markers.len() + m.ranges.len(),
    });
    match c.page {
        Tab::Regions => {
            for r in s.regions.iter() {
                let Some(h) = s.shapes.get(&r.id) else {
                    continue;
                };
                list.push(Row {
                    id: (&r.id).into(),
                    route: (&r.track_id).into(),
                    name: (&h.name).into(),
                    tags: (&h.tags).into(),
                    channels: h.sources.len(),
                    effects: h.effects,
                    at: r.start,
                    len: r.length,
                    ..Row::default()
                });
            }
            for (index, r) in m.clips.iter().enumerate() {
                list.push(Row {
                    kind: Kind::Midi,
                    id: (&r.id).into(),
                    route: (&r.track).into(),
                    name: (&r.name).into(),
                    at: r.frame,
                    len: r.end_frame - r.frame,
                    index,
                    ..Row::default()
                });
            }
        }
        Tab::Sources => {
            for (index, p) in s.shapes.parents.iter().enumerate() {
                list.push(Row {
                    kind: Kind::Parent,
                    id: (&p.id).into(),
                    name: (&p.name).into(),
                    channels: p.channels as usize,
                    len: p.length,
                    info: (&p.captured_for).into(),
                    tags: (&p.tags).into(),
                    index,
                    ..Row::default()
                });
            }
        }
        Tab::Tracks => {
            for (index, t) in m
                .console
                .iter()
                .enumerate()
                .filter(|(_, r)| r.master)
                .chain(m.console.iter().enumerate().filter(|(_, r)| !r.master))
            {
                list.push(Row {
                    kind: Kind::Track,
                    id: (&t.id).into(),
                    name: (&t.name).into(),
                    channels: t.inputs as usize,
                    info: (&t.comment).into(),
                    index,
                    ..Row::default()
                });
            }
        }
        Tab::Groups => {
            for (index, g) in m.groups.iter().enumerate() {
                list.push(Row {
                    kind: Kind::Group,
                    id: (&g.id).into(),
                    name: (&g.name).into(),
                    channels: g.tracks.len(),
                    route: g.tracks.first().map(SharedString::from).unwrap_or_default(),
                    index,
                    ..Row::default()
                });
            }
        }
        Tab::Markers => {
            for (range, items) in [(false, &m.markers), (true, &m.ranges)] {
                for (index, r) in items.iter().enumerate() {
                    list.push(Row {
                        kind: if range { Kind::Range } else { Kind::Marker },
                        id: (&r.id).into(),
                        name: (&r.name).into(),
                        at: r.frame,
                        len: r.end - r.frame,
                        index,
                        ..Row::default()
                    });
                }
            }
        }
    }
    list
}

// The transport, mixer and browser do not share an invalidation boundary.
// Observe the actual immutable data, including replacements at equal revision.
struct SnapshotKey {
    instance: String,
    config: Config,
    query: String,
    regions: Weak<[AudioRegion]>,
    shapes: Weak<clips::Map>,
    music: Weak<Music>,
}

impl Browser {
    // A hidden source can still be selected in the timeline context menu.
    // Object IDs may repeat on another activation, even at the same revision.
    fn keep_session(&mut self, instance: Option<&str>) {
        if self
            .key
            .as_ref()
            .is_some_and(|k| Some(k.instance.as_str()) != instance)
        {
            self.key = None;
            self.rows = Index::default();
            self.anchor = None;
            self.focus = None;
            self.revealed = None;
            self.typing = false;
        }
    }

    fn same_clips(&self, music: &Music) -> bool {
        // Mixer edits replace Music too. Only compare the displayed clip
        // fields, never note/event arrays or the audio region collection.
        self.rows
            .items
            .iter()
            .rev()
            .take_while(|r| r.kind == Kind::Midi)
            .map(|r| {
                (
                    r.id.as_str(),
                    r.route.as_str(),
                    r.name.as_str(),
                    r.at,
                    r.len,
                )
            })
            .eq(music.clips.iter().rev().map(|c| {
                (
                    c.id.as_str(),
                    c.track.as_str(),
                    c.name.as_str(),
                    c.frame,
                    c.end_frame - c.frame,
                )
            }))
    }

    fn update_rows(&mut self, s: &State, config: Config) {
        let version = &s.snap.version;
        let old = self.key.as_ref();
        let new_page = old.is_none_or(|k| k.config.page != config.page);
        let sort = old.is_none_or(|k| k.config != config);
        let filter = old.is_none_or(|k| k.query != self.query);
        let audio = old.is_none_or(|k| match config.page {
            Tab::Sources => !std::ptr::eq(k.shapes.as_ptr(), Arc::as_ptr(&s.shapes)),
            Tab::Regions => {
                !std::ptr::eq(k.shapes.as_ptr(), Arc::as_ptr(&s.shapes))
                    || !std::ptr::eq(k.regions.as_ptr(), Arc::as_ptr(&s.regions))
            }
            _ => false,
        });
        let music = config.page != Tab::Sources
            && old.is_none_or(|k| !std::ptr::eq(k.music.as_ptr(), Arc::as_ptr(&s.music)));
        if !new_page && !sort && !filter && !audio && !music {
            return;
        }
        let rebuild = new_page
            || audio
            || music && (config.page != Tab::Regions || !self.same_clips(&s.music));
        if rebuild {
            self.rows = Index::new(rows(s, config));
        }
        if rebuild || sort {
            self.rows.sort(config.key(), config.descending);
        }
        if rebuild || sort || filter || music && !self.query.trim().is_empty() {
            self.rows.filter(
                &self.query,
                s.music
                    .console
                    .iter()
                    .map(|t| (t.id.as_str(), t.name.as_str())),
            );
        }
        self.key = Some(SnapshotKey {
            instance: version.instance.clone(),
            config,
            query: self.query.clone(),
            regions: Arc::downgrade(&s.regions),
            shapes: Arc::downgrade(&s.shapes),
            music: Arc::downgrade(&s.music),
        });
        if new_page || sort || filter {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.revealed = None;
        }
        if new_page
            || filter
            || self
                .anchor
                .as_ref()
                .is_some_and(|id| self.rows.position(id).is_none())
        {
            self.anchor = None;
        }
        if new_page
            || self
                .focus
                .as_ref()
                .is_some_and(|id| self.rows.position(id).is_none())
        {
            self.focus = None;
        }
    }

    pub(super) fn status(&self, p: Layout) -> Value {
        if !p.regions {
            return Value::Null;
        }
        json!({"page":p.browser.page,"order":p.browser.order,"descending":p.browser.descending,"query":self.query,"typing":self.typing,"total":self.rows.len(),"ids":self.rows.iter().take(256).map(|r|&r.id).collect::<Vec<_>>(),"focus":self.focus})
    }
}
impl Live {
    pub(super) fn refresh_browser(&mut self) {
        let p = self.views.current;
        let b = &mut self.browser;
        b.keep_session(
            self.state
                .as_ref()
                .map(|s| s.snap.version.instance.as_str()),
        );
        if !p.regions || !matches!(p.page, Page::Editor | Page::Split) {
            b.typing = false;
            if !p.regions {
                b.revealed = None;
            }
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        b.update_rows(s, p.browser);
        let target = match p.browser.page {
            Tab::Regions => self.edit.region_id(),
            Tab::Tracks => Some(self.selected.as_str()),
            Tab::Sources => b.focus.as_deref(),
            _ => None,
        };
        if let Some(i) = b.rows.reveal(target, &mut b.revealed) {
            b.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }
    pub(super) fn set_browser(&mut self, a: &Value) -> Result<(), String> {
        let c = Config {
            page: serde_json::from_value(a["page"].clone()).map_err(|_| crate::tr("Список"))?,
            order: serde_json::from_value(a["order"].clone()).map_err(|_| crate::tr("Порядок"))?,
            descending: a["descending"].as_bool().ok_or(crate::tr("Направление"))?,
        };
        let query = a["query"]
            .as_str()
            .filter(|s| s.chars().count() <= 128 && !s.chars().any(char::is_control))
            .ok_or(crate::tr("Запрос"))?;
        self.browser.query = query.to_owned();
        self.browser.typing = false;
        self.change(|p| {
            if !matches!(p.page, Page::Editor | Page::Split) {
                p.page = Page::Editor;
            }
            p.regions = true;
            p.browser = c;
        });
        Ok(())
    }
    pub(super) fn chosen_material(&self, at: i64) -> Option<Material> {
        let id = self.browser.focus.as_deref()?;
        let s = self.state.as_ref()?;
        let source = s
            .shapes
            .parents
            .iter()
            .find(|p| p.channels > 0 && p.id == id)?;
        (at >= 0 && source.length <= s.snap.session.end - at).then(|| Material {
            id: (&source.id).into(),
            name: (&source.name).into(),
            len: source.length,
        })
    }
    pub(super) fn drop_material(&mut self, item: &Material, route: &str, at: i64) {
        if self
            .state
            .as_ref()
            .is_none_or(|s| at < 0 || item.len > s.snap.session.end - at)
        {
            self.status = crate::tr("Область выходит за границы сессии").into();
            return;
        }
        self.send(Action::Clip(
            json!({"op":"clip.place","track":route,"region":item.id,"at":at}),
        ));
    }
    fn browser_pick(&mut self, id: &str, kind: Kind, e: &MouseDownEvent, tags: bool) {
        // A refresh may reorder the list between drawing and mouse down.
        let p = self.views.current;
        if !p.regions || !matches!(p.page, Page::Editor | Page::Split) || self.state.is_none() {
            return;
        }
        self.refresh_browser();
        let Some(i) = self.browser.rows.position(id) else {
            return;
        };
        let Some(r) = self.browser.rows.get(i).filter(|r| r.kind == kind).cloned() else {
            return;
        };
        self.browser.typing = false;
        self.menu = None;
        self.menu_sample = None;
        let right = e.button == MouseButton::Right;
        let double = e.click_count == 2;
        self.browser.focus = Some(r.id.to_string());
        match r.kind {
            Kind::Audio => {
                if e.button == MouseButton::Middle {
                    self.send(Action::Seek(r.at));
                    return;
                }
                let mut ids = self.edit.objects();
                if e.modifiers.shift && !right {
                    let a = self
                        .browser
                        .anchor
                        .as_ref()
                        .and_then(|id| self.browser.rows.position(id))
                        .unwrap_or(i);
                    ids = self
                        .browser
                        .rows
                        .iter()
                        .skip(a.min(i))
                        .take(a.abs_diff(i) + 1)
                        .filter(|other| other.kind == Kind::Audio && other.id != r.id)
                        // 256 plus the clicked row triggers the existing limit.
                        .take(256)
                        .map(|r| r.id.to_string())
                        .collect();
                    ids.push(r.id.to_string());
                } else if (e.modifiers.control || e.modifiers.platform) && !right {
                    if let Some(n) = ids.iter().position(|id| *id == r.id) {
                        ids.remove(n);
                    } else {
                        ids.push(r.id.to_string());
                    }
                } else if !right || !ids.iter().any(|id| *id == r.id) {
                    ids = vec![r.id.to_string()];
                }
                if !e.modifiers.shift {
                    self.browser.anchor = Some(r.id.to_string());
                }
                if ids.is_empty() {
                    let _ = self.select_lanes("clear");
                    return;
                }
                if let Err(e) = self.select_objects(ids) {
                    self.status = e;
                    return;
                }
                let lane = self.selected.clone();
                self.choose(&lane);
                self.menu_at = e.position;
                if right {
                    self.menus.begin(true, e.position);
                    self.menu = Some(7);
                    self.floating = None;
                } else if double {
                    if tags {
                        self.region_tags(r.id.into(), r.tags.into(), e.position)
                    } else {
                        self.rename_region()
                    }
                }
            }
            Kind::Midi => {
                self.choose(&r.route);
                self.edit.clear();
                if let Some(c) = self.state.as_ref().and_then(|s| s.music.clips.get(r.index)) {
                    self.roll.choose(r.index, c);
                }
                if double {
                    self.show(Page::Piano);
                } else if e.button == MouseButton::Middle {
                    self.send(Action::Seek(r.at));
                }
            }
            Kind::Parent => {
                if double && let Some(s) = &self.state {
                    let at = s.snap.session.transport.sample;
                    let dest = self.selected.clone();
                    self.drop_material(
                        &Material {
                            id: r.id,
                            name: r.name,
                            len: r.len,
                        },
                        &dest,
                        at,
                    );
                } else if let Some(s) = &self.state
                    && let Some(src) = s.shapes.parents.get(r.index)
                {
                    let uses = if r.channels > 0 {
                        s.shapes
                            .values()
                            .filter(|h| h.sources == src.sources)
                            .count()
                    } else {
                        s.music
                            .clips
                            .iter()
                            .filter(|c| src.sources.contains(&c.source))
                            .count()
                    };
                    self.status = crate::i18n::message(
                        "{} · {} в плейлистах · {}",
                        &[
                            format_args!("{}", r.name),
                            format_args!("{}", uses),
                            format_args!("{}", clock(r.len.max(0) as u64, s.model.rate)),
                        ],
                    );
                }
            }
            Kind::Group => {
                if !r.route.is_empty() {
                    self.open_group(&r.route, e.position);
                }
            }
            Kind::Marker | Kind::Range => {
                let range = r.kind == Kind::Range;
                if right {
                    if let Some(s) = &self.state
                        && let Some(loc) = if range {
                            &s.music.ranges
                        } else {
                            &s.music.markers
                        }
                        .get(r.index)
                    {
                        self.browser_location(loc.clone(), range, e.position)
                    }
                } else {
                    if range {
                        self.edit.set_range(r.at, r.at + r.len);
                    }
                    self.send(Action::Seek(r.at));
                }
            }
            Kind::Track => {}
        }
    }
}

impl Live {
    pub(super) fn browser_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let p = self.views.current;
        if self.floating.is_some()
            || self.menu.is_some()
            || self.gesture.is_some()
            || !matches!(p.page, Page::Editor | Page::Split)
        {
            return false;
        }
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let b = &mut self.browser;
        if b.typing && p.regions {
            if matches!(key, "escape" | "enter" | "return") {
                if key == "escape" {
                    b.query.clear();
                }
                b.typing = false;
            } else if matches!(key, "backspace" | "delete") {
                if ctrl {
                    b.query.clear()
                } else {
                    b.query.pop();
                }
            } else if ctrl && matches!(key, "a" | "ф") {
                b.query.clear();
            } else {
                let value = if ctrl && matches!(key, "v" | "м") {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl || k.modifiers.alt {
                    None
                } else if key == "space" {
                    Some(" ".into())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.into()))
                };
                if let Some(text) = value {
                    let left = 128usize.saturating_sub(b.query.chars().count());
                    b.query
                        .extend(text.chars().filter(|c| !c.is_control()).take(left));
                }
            }
            return true;
        }
        if ctrl && p.regions && !k.modifiers.alt && !k.modifiers.shift && matches!(key, "f" | "а")
        {
            b.typing = true;
            return true;
        }
        if !ctrl && !k.modifiers.alt && k.modifiers.shift && !p.lab_keys {
            match key {
                "l" | "д" => self.change(|p| p.regions = !p.regions),
                "e" | "у" => self.change(|p| p.strip = !p.strip),
                _ => return false,
            }
            return true;
        }
        false
    }
    pub(super) fn browser_bar(&self, cx: &Context<Self>, p: Layout) -> Div {
        let query = &self.browser.query;
        let typing = self.browser.typing;
        let search: SharedString = if typing {
            format!("{query}│").into()
        } else if query.is_empty() {
            crate::tr("Поиск  Ctrl+F").into()
        } else {
            query.into()
        };
        let width = p.side as f32;
        row()
            .flex_none()
            .w(px(width))
            .gap(px(2.))
            .pr(px(1.))
            .child(
                row()
                    .flex_1()
                    .flex_shrink(1.)
                    .min_w_0()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if typing { GREEN } else { BLACK }))
                    .h(px(20.))
                    .bg(rgb(if typing { BLACK } else { 0x353535 }))
                    .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                        if v.browser.typing {
                            v.browser.typing = false;
                            cx.notify();
                        }
                    }))
                    .child(
                        label(
                            search,
                            if query.is_empty() && !typing {
                                MUTED
                            } else {
                                INK
                            },
                        )
                        .flex_1()
                        .truncate()
                        .px_1()
                        .text_size(px(11.))
                        .cursor_text()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                v.browser.typing = true;
                                cx.notify();
                            }),
                        ),
                    )
                    .when(!query.is_empty(), |b| {
                        b.child(label("×", INK).px_1().cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                v.browser.query.clear();
                                v.browser.typing = false;
                                cx.notify();
                            }),
                        ))
                    }),
            )
            .child(
                field("")
                    .w(px((width * 0.5).max(113.)))
                    .cursor_pointer()
                    .child(
                        label(
                            if p.browser.page == Tab::Tracks {
                                crate::tr("Дорожки")
                            } else {
                                p.browser.page.title()
                            },
                            INK,
                        )
                        .text_size(px(11.))
                        .flex_1()
                        .text_center()
                        .truncate(),
                    )
                    .child(label(" ▾ ", MUTED).border_l_1().border_color(rgb(BLACK)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            v.browser.typing = false;
                            v.floating = None;
                            v.menu_at = e.position;
                            v.menu = Some(8);
                            cx.notify();
                        }),
                    ),
            )
    }
    pub(super) fn browser_menu(&self, cx: &Context<Self>) -> Div {
        let config = self.views.current.browser;
        let pos = TABS
            .iter()
            .position(|t| *t == config.page)
            .unwrap_or_default();
        let mut menu = stack()
            .absolute()
            .right(px(1.))
            .top(px(
                (f32::from(self.menu_at.y) - 9. - pos as f32 * 18.).max(0.)
            ))
            .w(px(177.))
            .occlude()
            .bg(rgb(BAR))
            .border_1()
            .border_color(rgb(BLACK))
            .shadow_md()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.menu = None;
                cx.notify();
            }));
        for tab in TABS {
            menu = menu.child(
                label(tab.title(), INK)
                    .h(px(18.))
                    .px_1()
                    .text_size(px(11.))
                    .cursor_pointer()
                    .when(tab == config.page, |b| b.bg(rgb(0x508ca6)))
                    .hover(|b| b.bg(rgb(0x598dae)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            if tab != config.page {
                                v.browser.query.clear();
                                v.change(|p| {
                                    p.browser = Config {
                                        page: tab,
                                        ..Config::default()
                                    }
                                });
                            }
                            v.menu = None;
                            cx.notify();
                        }),
                    ),
            );
        }
        menu = menu.child(
            label(crate::tr("Сортировка"), MUTED)
                .h(px(19.))
                .text_size(px(10.))
                .px_1()
                .bg(rgb(0x222222)),
        );
        for (sort, title) in [
            (Sort::Default, crate::tr("Порядок Ardour")),
            (Sort::Name, crate::tr("Имя")),
            (Sort::Position, crate::tr("Начало")),
            (Sort::Length, crate::tr("Длина")),
            (Sort::Tags, crate::tr("Метки")),
        ] {
            if (sort == Sort::Position && !matches!(config.page, Tab::Regions | Tab::Markers))
                || (sort == Sort::Tags && !matches!(config.page, Tab::Regions | Tab::Sources))
                || (sort == Sort::Length && matches!(config.page, Tab::Tracks | Tab::Groups))
            {
                continue;
            }
            let suffix = if sort != config.order {
                ""
            } else if config.descending {
                " ▼"
            } else {
                " ▲"
            };
            menu = menu.child(
                label(format!("{title}{suffix}"), INK)
                    .h(px(19.))
                    .text_size(px(11.))
                    .px_1()
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(0x598dae)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            v.browser_sort(sort);
                            cx.notify();
                        }),
                    ),
            );
        }
        menu
    }
    fn browser_sort(&mut self, sort: Sort) {
        self.change(|p| {
            p.browser.descending =
                sort != Sort::Default && p.browser.key() == sort && !p.browser.descending;
            p.browser.order = sort;
        });
    }
}
const ROW: f32 = 18.5;
const ACTIVE: u32 = 0x508fa8;
fn cell(text: impl Into<SharedString>, width: f32, fg: u32) -> Div {
    label(text, fg)
        .h_full()
        .text_size(px(11.))
        .px(px(3.))
        .w(px(width))
        .flex_none()
        .truncate()
}
fn columns(p: Layout) -> Vec<(&'static str, Sort, f32)> {
    let w = f32::from(p.side) - 2.;
    let extras = if w >= 410. { 140. } else { 0. };
    let core = w - extras;
    let name = (core * 0.39).min(155.);
    let mut cols = match p.browser.page {
        Tab::Tracks => {
            return vec![
                (crate::tr("Имя"), Sort::Name, w - 128.),
                (crate::tr("В"), Sort::Default, 17.),
                (crate::tr("З"), Sort::Default, 17.),
                ("RS", Sort::Default, 20.),
                (crate::tr("М"), Sort::Default, 18.),
                (crate::tr("С"), Sort::Default, 18.),
                (crate::tr("Из"), Sort::Default, 19.),
                (crate::tr("Бл"), Sort::Default, 19.),
            ];
        }
        Tab::Regions => vec![
            (crate::tr("Имя"), Sort::Name, name),
            (crate::tr("# К"), Sort::Channels, 25.),
            ("# FX", Sort::Effects, 33.),
            (crate::tr("Метки"), Sort::Tags, core - name - 58.),
        ],
        Tab::Sources => vec![
            (crate::tr("Имя"), Sort::Name, name),
            (crate::tr("# К"), Sort::Channels, 25.),
            (crate::tr("Записано для"), Sort::Default, core - name - 25.),
        ],
        Tab::Groups => {
            return vec![
                (crate::tr("Группа"), Sort::Name, w - 97.),
                (crate::tr("Каналы"), Sort::Channels, 51.),
                (crate::tr("Связь"), Sort::Default, 46.),
            ];
        }
        Tab::Markers => {
            return vec![
                (crate::tr("Имя"), Sort::Name, w - 138.),
                (crate::tr("Начало"), Sort::Position, 69.),
                (crate::tr("Длина"), Sort::Length, 69.),
            ];
        }
    };
    if extras > 0. {
        if p.browser.page == Tab::Regions {
            cols.push((crate::tr("Начало"), Sort::Position, 70.));
        } else {
            cols.push((crate::tr("Метки"), Sort::Tags, 70.));
        }
        cols.push((crate::tr("Длина"), Sort::Length, 70.));
    }
    cols
}
impl Live {
    pub(super) fn browser_panel(&self, cx: &Context<Self>, p: Layout) -> Div {
        let mut header = row()
            .gap_0()
            .h(px(20.))
            .flex_none()
            .overflow_hidden()
            .bg(rgb(BAR));
        let cols = columns(p);
        for &(title, key, width) in &cols {
            let mut item = cell(title, width, INK)
                .when(width <= 20., |b| b.px_0().text_size(px(9.)).text_center())
                .relative()
                .border_r_1()
                .border_color(rgb(0x303030));
            if key != Sort::Default {
                item = item
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(0x555555)))
                    .when(key == p.browser.key() && width > 40., |b| {
                        b.child(
                            label(if p.browser.descending { "⌃" } else { "⌄" }, MUTED)
                                .text_size(px(9.))
                                .absolute()
                                .right(px(3.)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            v.browser_sort(key);
                            cx.notify();
                        }),
                    );
            }
            header = header.child(item);
        }
        let count = self.browser.rows.len();
        let list = uniform_list(
            "editor-browser",
            count,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| v.browser_row(cx, i, &cols))
                    .collect::<Vec<Div>>()
            }),
        )
        .track_scroll(&self.browser.scroll)
        .size_full()
        .flex_1()
        .min_h_0();
        stack()
            .flex_1()
            .bg(rgb(BLACK))
            .px(px(1.))
            .overflow_hidden()
            .child(header)
            .when(count == 0, |b| {
                b.child(label(crate::tr("Нет совпадений"), MUTED).p_2())
            })
            .child(list)
    }
    fn browser_row(&self, cx: &Context<Self>, i: usize, cols: &[(&str, Sort, f32)]) -> Option<Div> {
        let r = self.browser.rows.get(i)?;
        let s = self.state.as_ref()?;
        if r.kind == Kind::Track {
            return Some(self.browser_track(cx, s.music.console.get(r.index)?, cols));
        }
        let active = match r.kind {
            Kind::Audio => self.edit.selected(&r.id),
            Kind::Midi => {
                self.selected == r.route && self.browser.focus.as_deref() == Some(r.id.as_str())
            }
            _ => self.browser.focus.as_deref() == Some(r.id.as_str()),
        };
        let fg = if active { BLACK } else { INK };
        let kind = r.kind;
        let rate = s.model.rate;
        let mut body = row()
            .gap_0()
            .w_full()
            .h(px(ROW))
            .overflow_hidden()
            .cursor_pointer()
            .bg(rgb(if active { ACTIVE } else { BLACK }))
            .when(!active, |b| b.hover(|b| b.bg(rgb(0x283640))));
        for &(_, key, width) in cols {
            let value = if key == Sort::Default && r.kind == Kind::Group {
                if s.music.groups.get(r.index)?.active {
                    crate::tr("Вкл").into()
                } else {
                    crate::tr("Выкл").into()
                }
            } else {
                r.text(key, rate)
            };
            let mut item = cell(value, width, fg)
                .when(key == Sort::Name, |b| b.pl(px(11.)))
                .when(matches!(key, Sort::Length | Sort::Position), |b| {
                    b.px(px(1.)).text_size(px(9.)).flex().items_center()
                });
            if key == Sort::Tags && r.kind == Kind::Audio {
                let id = r.id.clone();
                item = item.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            cx.stop_propagation();
                            v.browser_pick(&id, kind, e, true);
                            cx.notify();
                        }
                    }),
                );
            }
            body = body.child(item);
        }
        for key in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            let id = r.id.clone();
            body = body.on_mouse_down(
                key,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.browser_pick(&id, kind, e, false);
                    cx.notify();
                }),
            );
        }
        if matches!(r.kind, Kind::Parent | Kind::Audio) {
            let item = Material {
                id: r.id.clone(),
                name: r.name.clone(),
                len: r.len,
            };
            return Some(
                div().h(px(ROW)).child(
                    body.id(r.material_id())
                        .on_drag(item, |x, _, _, cx| cx.new(|_| x.clone())),
                ),
            );
        }
        Some(body)
    }

    fn browser_track(&self, cx: &Context<Self>, t: &Strip, cols: &[(&str, Sort, f32)]) -> Div {
        let selected = self.selected_lane(&t.id);
        let id = t.id.clone();
        let popup = t.id.clone();
        let title = cell(
            t.name.clone(),
            cols[0].2,
            if selected { BLACK } else { INK },
        )
        .cursor_pointer()
        .id(SharedString::from(format!("browser-track-{}", t.id)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                v.browser.typing = false;
                v.select_header(&id, e);
                if v.selected == id {
                    v.choose(&id);
                }
                if e.click_count == 2 {
                    v.rename_route(&id, e.position);
                }
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                v.track_popup(&popup, e.position);
                cx.notify();
            }),
        )
        .on_drag(order::Moving::from_strip(t), |m, _, _, cx| {
            cx.new(|_| m.clone())
        });
        let mut body = row()
            .gap_0()
            .h(px(ROW))
            .bg(rgb(if selected { ACTIVE } else { BLACK }))
            .child(title);
        let show = if t.master {
            self.views.current.timing.master
        } else {
            !self.views.tracks.hidden(&t.id)
        };
        let armed = self.armed_for(&t.id);
        for (i, (on, enabled, tone, op)) in [
            (show, true, INK, "show"),
            (armed, t.recordable, RED, "arm"),
            (t.record_safe, t.recordable, RED, "console.record_safe"),
            (self.strip_muted(t), true, 0xffdd38, "console.mute"),
            (t.solo, t.can_solo, GREEN, "console.solo"),
            (t.isolate, t.can_solo, GREEN, "console.isolate"),
            (t.safe, t.can_solo, GREEN, "console.safe"),
        ]
        .into_iter()
        .enumerate()
        {
            let w = cols[i + 1].2;
            if !enabled {
                body = body.child(div().flex_none().w(px(w)));
                continue;
            }
            let route = t.id.clone();
            let master = t.master;
            body = body.child(
                div()
                    .flex_none()
                    .flex()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .w(px(w))
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(0x5d6164)))
                    .child(if i == 0 {
                        label(
                            if on { "☑" } else { "□" },
                            if selected { BLACK } else { MUTED },
                        )
                        .text_size(px(10.))
                    } else {
                        div()
                            .size(px(6.))
                            .bg(rgb(if on { tone } else { tint(tone, BLACK, 19) }))
                            .when(i == 1 || i == 4, |b| b.rounded(px(4.)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            match op {
                                "show" if master => v.change(|p| p.timing.master = !show),
                                "show" => v.channel_view(&route, |l| l.visible = !show),
                                "arm" => {
                                    v.toggle_member(&route);
                                }
                                _ => v.send(Action::Console(
                                    json!({"op":op,"route":route,"enabled":!on}),
                                )),
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        Self::drop_rows(cx, body, t)
    }
}
#[cfg(test)]
mod tests {
    use super::{Config, Kind, Layout, Row, Sort, TABS, columns, natural};
    #[test]
    fn visible_rows_format_only_requested_fields_and_reuse_them() {
        let r = Row {
            id: "region-17".into(),
            name: "Дубль".into(),
            at: 48000,
            len: 96000,
            channels: 2,
            ..Row::default()
        };
        assert_eq!(r.text(Sort::Name, 48000).as_str(), "Дубль");
        assert!(r.display.get().is_none());
        assert_eq!(r.text(Sort::Channels, 48000).as_str(), "2");
        assert!(r.display().position.get().is_none());
        assert_eq!(r.text(Sort::Position, 48000).as_str(), "00:00:01.000");
        assert_eq!(r.text(Sort::Length, 48000).as_str(), "00:00:02.000");
        assert_eq!(r.material_id().as_str(), "material-region-17");
        let text = r.display().position.get().unwrap();
        for _ in 0..128 {
            assert_eq!(r.text(Sort::Position, 48000), *text);
        }
        assert!(std::ptr::eq(text, r.display().position.get().unwrap()));
        let marker = Row {
            kind: Kind::Marker,
            ..Row::default()
        };
        assert!(marker.text(Sort::Length, 48000).is_empty());
    }
    #[test]
    fn native_name_order_and_long_take_numbers() {
        let mut names = ["Keys", "Ян", "Ника · 10", "Ника · 2", "Этюд", "Анна"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            ["Анна", "Ника · 2", "Ника · 10", "Этюд", "Ян", "Keys"]
        );
        assert!(natural("Take123456789012345678901", "Take1000000000000000000000").is_lt());
    }
    #[test]
    fn signed_utf8_order_and_numeric_padding_are_stable() {
        let mut names = [
            "Я 01", "Я 10", "0", "Ё", "Я 0", "Я 1", "Ю", "あ", "Я 00", "A", "Я", "😊", "É", "Я 2",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "É", "Ё", "Ю", "Я", "Я 0", "Я 00", "Я 1", "Я 01", "Я 2", "Я 10", "あ", "😊", "0",
                "A"
            ]
        );
    }
    #[test]
    fn hidden_focus_cannot_carry_to_a_source_with_the_same_id_in_another_session() {
        use super::{Browser, SnapshotKey};
        use std::sync::{Arc, Weak};
        for next in [None, Some("other")] {
            let mut browser = Browser {
                key: Some(SnapshotKey {
                    instance: "first".into(),
                    config: Config::default(),
                    query: String::new(),
                    regions: Arc::downgrade(&Arc::from([])),
                    shapes: Weak::new(),
                    music: Weak::new(),
                }),
                focus: Some("same-id".into()),
                anchor: Some("same-id".into()),
                revealed: Some(("same-id".into(), 5)),
                ..Browser::default()
            };
            browser.keep_session(Some("first"));
            assert_eq!(browser.focus.as_deref(), Some("same-id"));
            browser.keep_session(next);
            assert!(browser.key.is_none() && browser.focus.is_none());
            assert!(browser.anchor.is_none() && browser.revealed.is_none());
        }
    }

    #[test]
    fn browser_width_includes_all_columns() {
        for page in TABS {
            for side in [216, 272, 385, 410, 470, 720] {
                let p = Layout {
                    side,
                    browser: Config {
                        page,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                assert!(
                    (columns(p).iter().map(|c| c.2).sum::<f32>() + 2. - f32::from(side)).abs()
                        < 0.01
                );
            }
        }
    }
}
