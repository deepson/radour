// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-03. Rows are indexed by object identity, never by title, track or frame.
//! Match Ardour's whole-file vs active-playlist split. Only visible rows
//! are materialised as GPUI elements. Transport ticks reuse the index.
use super::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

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
            Self::Tracks => "Дорожки и шины",
            Self::Sources => "Источники",
            Self::Regions => "Области",
            Self::Groups => "Группы дорожек и шин",
            Self::Markers => "Области и маркеры",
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
    id: String,
    name: String,
    route: String,
    info: String,
    tags: String,
    channels: usize,
    effects: usize,
    at: i64,
    len: i64,
    index: usize,
}
#[derive(Default)]
pub(super) struct Browser {
    scroll: UniformListScrollHandle,
    query: String,
    typing: bool,
    anchor: Option<String>,
    focus: Option<String>,
    key: Option<(u64, Config, String)>,
    rows: Vec<Row>,
    revealed: Option<String>,
}
#[derive(Clone)]
pub(super) struct Material {
    id: String,
    name: String,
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
fn natural(mut a: &str, mut b: &str) -> Ordering {
    // Ardour on Linux uses native signed bytes, so Cyrillic comes before ASCII.
    while let (Some(&x), Some(&y)) = (a.as_bytes().first(), b.as_bytes().first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ia = a.bytes().take_while(u8::is_ascii_digit).count();
            let ib = b.bytes().take_while(u8::is_ascii_digit).count();
            let (n, m) = (
                a[..ia].trim_start_matches('0'),
                b[..ib].trim_start_matches('0'),
            );
            let cmp = n.len().cmp(&m.len()).then(n.cmp(m)).then(ia.cmp(&ib));
            if cmp != Ordering::Equal {
                return cmp;
            }
            (a, b) = (&a[ia..], &b[ib..]);
        } else {
            let (c, d) = (a.chars().next().unwrap(), b.chars().next().unwrap());
            let cmp = (x as i8).cmp(&(y as i8)).then(c.cmp(&d));
            if cmp != Ordering::Equal {
                return cmp;
            }
            (a, b) = (&a[c.len_utf8()..], &b[d.len_utf8()..]);
        }
    }
    a.len().cmp(&b.len())
}
fn rows(s: &State, c: Config, query: &str) -> Vec<Row> {
    let mut list = Vec::new();
    let m = &s.music;
    match c.page {
        Tab::Regions => {
            for r in s.regions.iter() {
                let Some(h) = s.shapes.get(&r.id) else {
                    continue;
                };
                list.push(Row {
                    id: r.id.clone(),
                    route: r.track_id.clone(),
                    name: h.name.clone(),
                    tags: h.tags.clone(),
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
                    id: r.id.clone(),
                    route: r.track.clone(),
                    name: r.name.clone(),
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
                    id: p.id.clone(),
                    name: p.name.clone(),
                    channels: p.channels as usize,
                    len: p.length,
                    info: p.captured_for.clone(),
                    tags: p.tags.clone(),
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
                    id: t.id.clone(),
                    name: t.name.clone(),
                    channels: t.inputs as usize,
                    info: t.comment.clone(),
                    index,
                    ..Row::default()
                });
            }
        }
        Tab::Groups => {
            for (index, g) in m.groups.iter().enumerate() {
                list.push(Row {
                    kind: Kind::Group,
                    id: g.id.clone(),
                    name: g.name.clone(),
                    channels: g.tracks.len(),
                    route: g.tracks.first().cloned().unwrap_or_default(),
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
                        id: r.id.clone(),
                        name: r.name.clone(),
                        at: r.frame,
                        len: r.end - r.frame,
                        index,
                        ..Row::default()
                    });
                }
            }
        }
    }
    if !query.trim().is_empty() {
        let q = query.trim().to_lowercase();
        let routes: HashSet<_> = m
            .console
            .iter()
            .filter(|r| r.name.to_lowercase().contains(&q))
            .map(|r| r.id.as_str())
            .collect();
        list.retain(|r| {
            routes.contains(r.route.as_str())
                || [&r.name, &r.tags, &r.info]
                    .iter()
                    .any(|v| v.to_lowercase().contains(&q))
        });
    }
    let order = c.key();
    if order != Sort::Default {
        list.sort_by(|a, b| {
            let cmp = match order {
                Sort::Channels => a.channels.cmp(&b.channels),
                Sort::Effects => a.effects.cmp(&b.effects),
                Sort::Tags => natural(&a.tags, &b.tags),
                Sort::Position => a.at.cmp(&b.at),
                Sort::Length => a.len.cmp(&b.len),
                _ => Ordering::Equal,
            }
            .then_with(|| natural(&a.name, &b.name))
            .then(a.at.cmp(&b.at));
            if c.descending { cmp.reverse() } else { cmp }
        });
    } else if c.descending {
        list.reverse();
    }
    list
}
impl Browser {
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
        if !p.regions || !matches!(p.page, Page::Editor | Page::Split) {
            b.typing = false;
            if !p.regions {
                b.revealed = None;
            }
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let key = (s.snap.version.revision, p.browser, b.query.clone());
        if b.key.as_ref() != Some(&key) {
            let changed = b.key.as_ref().is_none_or(|k| k.1 != key.1 || k.2 != key.2);
            b.rows = rows(s, p.browser, &b.query);
            b.key = Some(key);
            if changed {
                b.scroll.scroll_to_item(0, ScrollStrategy::Top);
                b.anchor = None;
                b.revealed = None;
                b.focus = None;
            }
        }
        let target = match p.browser.page {
            Tab::Regions => self.edit.region_id(),
            Tab::Tracks => Some(self.selected.as_str()),
            _ => None,
        };
        if target != b.revealed.as_deref() {
            b.revealed = target.map(str::to_owned);
            if let Some(id) = target
                && let Some(i) = b.rows.iter().position(|r| r.id == id)
            {
                b.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
            }
        }
    }
    pub(super) fn set_browser(&mut self, a: &Value) -> Result<(), String> {
        let c = Config {
            page: serde_json::from_value(a["page"].clone()).map_err(|_| "Список")?,
            order: serde_json::from_value(a["order"].clone()).map_err(|_| "Порядок")?,
            descending: a["descending"].as_bool().ok_or("Направление")?,
        };
        let query = a["query"]
            .as_str()
            .filter(|s| s.chars().count() <= 128 && !s.chars().any(char::is_control))
            .ok_or("Запрос")?;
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
            id: source.id.clone(),
            name: source.name.clone(),
            len: source.length,
        })
    }
    pub(super) fn drop_material(&mut self, item: &Material, route: &str, at: i64) {
        if self
            .state
            .as_ref()
            .is_none_or(|s| at < 0 || item.len > s.snap.session.end - at)
        {
            self.status = "Область выходит за границы сессии".into();
            return;
        }
        self.send(Action::Clip(
            json!({"op":"clip.place","track":route,"region":item.id,"at":at}),
        ));
    }
    fn browser_pick(&mut self, i: usize, e: &MouseDownEvent, tags: bool) {
        let Some(r) = self.browser.rows.get(i).cloned() else {
            return;
        };
        self.browser.typing = false;
        self.menu = None;
        self.menu_sample = None;
        let right = e.button == MouseButton::Right;
        let double = e.click_count == 2;
        self.browser.focus = Some(r.id.clone());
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
                        .and_then(|id| self.browser.rows.iter().position(|r| r.id == *id))
                        .unwrap_or(i);
                    ids = self.browser.rows[a.min(i)..=a.max(i)]
                        .iter()
                        .filter(|other| other.kind == Kind::Audio && other.id != r.id)
                        .map(|r| r.id.clone())
                        .collect();
                    ids.push(r.id.clone());
                } else if (e.modifiers.control || e.modifiers.platform) && !right {
                    if let Some(n) = ids.iter().position(|id| *id == r.id) {
                        ids.remove(n);
                    } else {
                        ids.push(r.id.clone());
                    }
                } else if !right || !ids.contains(&r.id) {
                    ids = vec![r.id.clone()];
                }
                if !e.modifiers.shift {
                    self.browser.anchor = Some(r.id.clone());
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
                        self.region_tags(r.id, r.tags, e.position)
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
                    self.status = format!(
                        "{} · {} в плейлистах · {}",
                        r.name,
                        uses,
                        clock(r.len.max(0) as u64, s.model.rate)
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
        let search = if typing {
            format!("{query}│")
        } else if query.is_empty() {
            "Поиск  Ctrl+F".into()
        } else {
            query.clone()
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
                                "Дорожки"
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
            label("Сортировка", MUTED)
                .h(px(19.))
                .text_size(px(10.))
                .px_1()
                .bg(rgb(0x222222)),
        );
        for (sort, title) in [
            (Sort::Default, "Порядок Ardour"),
            (Sort::Name, "Имя"),
            (Sort::Position, "Начало"),
            (Sort::Length, "Длина"),
            (Sort::Tags, "Метки"),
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
                ("Имя", Sort::Name, w - 128.),
                ("В", Sort::Default, 17.),
                ("З", Sort::Default, 17.),
                ("RS", Sort::Default, 20.),
                ("М", Sort::Default, 18.),
                ("С", Sort::Default, 18.),
                ("Из", Sort::Default, 19.),
                ("Бл", Sort::Default, 19.),
            ];
        }
        Tab::Regions => vec![
            ("Имя", Sort::Name, name),
            ("# К", Sort::Channels, 25.),
            ("# FX", Sort::Effects, 33.),
            ("Метки", Sort::Tags, core - name - 58.),
        ],
        Tab::Sources => vec![
            ("Имя", Sort::Name, name),
            ("# К", Sort::Channels, 25.),
            ("Записано для", Sort::Default, core - name - 25.),
        ],
        Tab::Groups => {
            return vec![
                ("Группа", Sort::Name, w - 97.),
                ("Каналы", Sort::Channels, 51.),
                ("Связь", Sort::Default, 46.),
            ];
        }
        Tab::Markers => {
            return vec![
                ("Имя", Sort::Name, w - 138.),
                ("Начало", Sort::Position, 69.),
                ("Длина", Sort::Length, 69.),
            ];
        }
    };
    if extras > 0. {
        if p.browser.page == Tab::Regions {
            cols.push(("Начало", Sort::Position, 70.));
        } else {
            cols.push(("Метки", Sort::Tags, 70.));
        }
        cols.push(("Длина", Sort::Length, 70.));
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
        for (title, key, width) in columns(p) {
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
                let cols = columns(p);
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
                b.child(label("Нет совпадений", MUTED).p_2())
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
            Kind::Midi => self.selected == r.route && self.browser.focus.as_ref() == Some(&r.id),
            _ => self.browser.focus.as_ref() == Some(&r.id),
        };
        let fg = if active { BLACK } else { INK };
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
            let value = match key {
                Sort::Name => r.name.clone(),
                Sort::Tags => r.tags.clone(),
                Sort::Effects => r.effects.to_string(),
                Sort::Channels => r.channels.to_string(),
                Sort::Default if r.kind == Kind::Group => {
                    if s.music.groups.get(r.index)?.active {
                        "Вкл".into()
                    } else {
                        "Выкл".into()
                    }
                }
                Sort::Default => r.info.clone(),
                Sort::Position => clock(r.at.max(0) as u64, rate),
                Sort::Length if r.kind == Kind::Marker => String::new(),
                Sort::Length => clock(r.len.max(0) as u64, rate),
            };
            let mut item = cell(value, width, fg)
                .when(key == Sort::Name, |b| b.pl(px(11.)))
                .when(matches!(key, Sort::Length | Sort::Position), |b| {
                    b.px(px(1.)).text_size(px(9.)).flex().items_center()
                });
            if key == Sort::Tags && r.kind == Kind::Audio {
                item = item.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if e.click_count == 2 {
                            cx.stop_propagation();
                            v.browser_pick(i, e, true);
                            cx.notify();
                        }
                    }),
                );
            }
            body = body.child(item);
        }
        for key in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            body = body.on_mouse_down(
                key,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.browser_pick(i, e, false);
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
                    body.id(SharedString::from(format!("material-{}", r.id)))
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
    use super::{Config, Layout, TABS, columns, natural};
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
