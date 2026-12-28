// SPDX-License-Identifier: GPL-3.0-or-later
//! Editor time axes and positioning. See gtk2_ardour/editor_rulers.cc,
//! audio_clock.cc and libs/temporal/time.cc (sample_to_timecode).
use super::*;
use daw_control::engine::{Marker, MarkerKind, Music};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Clock {
    Bbt,
    Timecode,
    Minutes,
    Seconds,
    Samples,
}
pub(super) const CLOCKS: [(Clock, &str); 5] = [
    (Clock::Timecode, "Тайм-код"),
    (Clock::Bbt, "Такты:Доли"),
    (Clock::Minutes, "Минуты:Секунды"),
    (Clock::Seconds, "Секунды"),
    (Clock::Samples, "Сэмплы"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Grid {
    Bar,
    Quarter,
    Eighth,
    Sixteenth,
    Thirtysecond,
    Triplet,
    Second,
    Tenth,
    Frame,
    Sample,
    Edges,
    Marks,
}
pub(super) const GRIDS: [(Grid, &str); 12] = [
    (Grid::Bar, "Такт"),
    (Grid::Quarter, "1/4 нота"),
    (Grid::Eighth, "1/8 нота"),
    (Grid::Sixteenth, "1/16 нота"),
    (Grid::Thirtysecond, "1/32 нота"),
    (Grid::Triplet, "1/8 триоль"),
    (Grid::Second, "1 с"),
    (Grid::Tenth, "100 мс"),
    (Grid::Frame, "Тайм-код"),
    (Grid::Sample, "Сэмпл"),
    (Grid::Edges, "Края аудио"),
    (Grid::Marks, "Метки"),
];
impl Grid {
    pub fn musical(self) -> bool {
        !matches!(
            self,
            Self::Second | Self::Tenth | Self::Frame | Self::Sample | Self::Edges | Self::Marks
        )
    }
    fn label(self) -> &'static str {
        crate::tr(GRIDS.iter().find(|r| r.0 == self).unwrap().1)
    }
}
pub(super) const PANELS: [(&str, &str); 13] = [
    ("minutes", "Минуты:Секунды"),
    ("timecode", "Тайм-код"),
    ("samples", "Сэмплы"),
    ("beats", "Такты:Доли"),
    ("tempo", "Темп и размер"),
    ("ranges", "Маркеры выделений"),
    ("positions", "Маркеры позиций"),
    ("dialogue", "Реплики"),
    ("master", "Мастер в редакторе"),
    ("heights", "Высоты из сессии"),
    ("sections", "Маркеры аранжировки"),
    ("cd_marks", "Маркеры дорожек CD"),
    ("cue_marks", "Маркеры Cue"),
];
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Timing {
    minutes: bool,
    timecode: bool,
    samples: bool,
    beats: bool,
    tempo: bool,
    ranges: bool,
    positions: bool,
    sections: bool,
    cd_marks: bool,
    cue_marks: bool,
    pub dialogue: bool,
    pub master: bool,
    pub heights: bool,
    pub clocks: [Clock; 2],
    pub big_clock: Clock,
    pub grid: Grid,
    pub snap: bool,
    pub samples_per_pixel: u32,
    pub nudge: u32,
    pub nudge_unit: nudge::Unit,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            minutes: true,
            timecode: true,
            samples: false,
            beats: false,
            tempo: false,
            ranges: true,
            positions: true,
            sections: false,
            cd_marks: false,
            cue_marks: false,
            dialogue: true,
            master: true,
            heights: true,
            clocks: [Clock::Bbt, Clock::Timecode],
            big_clock: Clock::Timecode,
            grid: Grid::Quarter,
            snap: false,
            samples_per_pixel: 0,
            nudge: 0,
            nudge_unit: nudge::Unit::Timecode,
        }
    }
}
impl Timing {
    fn panel(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "minutes" => &mut self.minutes,
            "timecode" => &mut self.timecode,
            "samples" => &mut self.samples,
            "beats" => &mut self.beats,
            "tempo" => &mut self.tempo,
            "positions" => &mut self.positions,
            "sections" => &mut self.sections,
            "cd_marks" => &mut self.cd_marks,
            "cue_marks" => &mut self.cue_marks,
            "ranges" => &mut self.ranges,
            "master" => &mut self.master,
            "heights" => &mut self.heights,
            "dialogue" => &mut self.dialogue,
            _ => return None,
        })
    }
    pub fn set(&mut self, key: &str, on: bool) {
        if let Some(flag) = self.panel(key) {
            *flag = on;
        }
    }
    pub(super) fn visible(mut self, key: &str) -> bool {
        self.panel(key).is_some_and(|b| *b)
    }
    pub fn valid(self) -> bool {
        self.samples_per_pixel <= 1048576
            && PANELS[..7]
                .iter()
                .chain(&PANELS[10..])
                .any(|(key, _)| self.visible(key))
    }
}

// Multiply indices by a fractional period at the origin. Never accumulate
// rounded sample counts at fractional BPM or 30000/1001 fps.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    period: f64,
    offset: i64,
}
impl Step {
    fn new(period: f64) -> Self {
        Self {
            period: period.max(1.),
            offset: 0,
        }
    }
    fn index(self, frame: i64) -> f64 {
        frame.saturating_add(self.offset) as f64 / self.period
    }
    fn at(self, n: i64) -> i64 {
        ((n as f64 * self.period).round() as i64).saturating_sub(self.offset)
    }
    fn adjacent(self, here: i64, next: bool) -> i64 {
        let n = self.index(here).round() as i64;
        let a = self.at(n);
        if next && a <= here {
            self.at(n + 1)
        } else if !next && a >= here {
            self.at(n - 1)
        } else {
            a
        }
    }
    pub fn snap(self, frame: i64, scale: Scale) -> i64 {
        let n = self.at(self.index(frame).round() as i64);
        if (scale.x(n) - scale.x(frame)).abs() <= 10. {
            n
        } else {
            frame
        }
    }
    fn ticks(self, scale: Scale, min: f64) -> impl Iterator<Item = (i64, i64)> {
        let distance = scale.span as f64 * min / f64::from(scale.width);
        let count = (distance / self.period).max(1.);
        let unit = 10f64.powf(count.log10().floor());
        let stride = ([1., 2., 5., 10.]
            .into_iter()
            .map(|n| n * unit)
            .find(|n| *n >= count)
            .unwrap_or(count)
            .round() as i64)
            .max(1);
        let first = (self.index(scale.start).floor() as i64).div_euclid(stride);
        let last = (self.index(scale.start + scale.span).ceil() as i64).div_euclid(stride);
        (first..=last)
            .take(2048)
            .map(move |k| (k, self.at(k * stride)))
    }
}
#[derive(Clone, Copy)]
struct Axis {
    rate: i64,
    fps: f64,
    tc_rate: u32,
    drop: bool,
    offset: i64,
    beat: f64,
    meter: i64,
    denom: i64,
    simple: bool,
}
pub(super) fn origin_clock(s: &State) -> String {
    Axis::new(&s.music, s.model.rate).timecode(0)
}
impl Axis {
    fn new(m: &Music, rate: u32) -> Self {
        Self {
            rate: rate.into(),
            fps: m.fps.max(1.),
            tc_rate: m.tc_rate.max(1),
            drop: m.drop,
            offset: m.offset,
            beat: f64::from(rate) * 60. / m.bpm.max(1.),
            meter: m.meter[0].max(1),
            denom: m.meter[1].max(1),
            simple: m.simple,
        }
    }
    fn nearest_bar(self, at: i64) -> (i64, i64) {
        let bar = self.step(Grid::Bar);
        let n = bar.index(at).round() as i64;
        (bar.at(n), n + 1)
    }
    fn step(self, g: Grid) -> Step {
        if !self.simple && g.musical() {
            return Step::new(self.rate as f64);
        }
        Step::new(match g {
            Grid::Bar => self.beat * 4. * self.meter as f64 / self.denom as f64,
            Grid::Quarter => self.beat,
            Grid::Eighth => self.beat / 2.,
            Grid::Sixteenth => self.beat / 4.,
            Grid::Thirtysecond => self.beat / 8.,
            Grid::Triplet => self.beat / 3.,
            Grid::Second | Grid::Edges | Grid::Marks => self.rate as f64,
            Grid::Tenth => self.rate as f64 / 10.,
            Grid::Frame => {
                return Step {
                    period: f64::from(self.tc_rate) / self.fps,
                    offset: self.offset,
                };
            }
            Grid::Sample => 1.,
        })
    }
    fn timecode(self, t: i64) -> String {
        let value = self.step(Grid::Frame).index(t);
        let mut f = value.abs().round() as i64;
        let fps = if self.drop {
            f += 18 * (f / 17982) + 2 * ((f % 17982 - 2) / 1798);
            30
        } else {
            self.fps.round() as i64
        };
        format!(
            "{}{:02}:{:02}:{:02}{}{:02}",
            if value < 0. { "−" } else { "" },
            f / fps / 3600,
            f / fps / 60 % 60,
            f / fps % 60,
            if self.drop { ";" } else { ":" },
            f % fps
        )
    }
}
impl Timing {
    fn grid_for(self, a: Axis) -> Grid {
        if self.grid.musical() && !a.simple {
            Grid::Second
        } else {
            self.grid
        }
    }
    pub fn magnet(self, s: &State, bypass: bool, anchors: &Anchors) -> Option<Magnet> {
        let a = Axis::new(&s.music, s.model.rate);
        (self.snap && !bypass).then(|| anchors.grid(self.grid_for(a), a))
    }
}
mod bounce;
mod bundles;
mod finder;
mod groups;
pub(super) mod normalize;
pub(super) mod nudge;
pub(super) mod onsets;
mod pins;
pub(super) mod points;
mod properties;
mod scenes;
mod sections;
mod silence;
mod strip_info;
pub(super) use strip_info::HEIGHTS;
mod timefx;

#[derive(Clone)]
enum Popup {
    Fold(String, Option<String>),
    Connections(connections::Grid),
    Find(usize),
    Point(Box<points::Editor>),
    Normalize(Box<normalize::Panel>),
    Nudge(nudge::Panel),
    Properties(Box<properties::Panel>),
    Silence(Box<silence::Panel>),
    Onsets(Box<onsets::Panel>),
    TimeFx(Box<timefx::Panel>),
    Pins(Box<pins::Panel>),
    Bundles(Box<bundles::Panel>),
    Repeat,
    Bounce(Box<bounce::Panel>),
    Rows,
    Modes(bool),
    Grids,
    Clock(usize),
    Mini,
    Summary,
    Location(Marker, bool),
    Add(i64, MarkerKind),
    Launcher(i64),
    Name(Option<String>, i64, i64),
    Rename(String),
    Vca(String, bool),
    Playlists(String),
    Sets(Vec<String>),
    SetName(Vec<String>, &'static str),
    PlaylistName(String, String, &'static str),
    MidiRegion(i64),
    ClipName(String),
    ClipTags(String),
    Alias(String, String),
    Picker(patchbay::Picker),
    MixMenu(u8),
    Switch(String, bool),
    MixName(u8, bool),
    LayerView(String),
    Track(String),
    Group(Box<daw_control::engine::RouteGroup>),
    Height(String),
    Comment(String),
    Color(String),
    Selection(i64, i64),
    Fade(bool),
    Locate,
}
pub(super) struct Floating {
    menu: Popup,
    plugins: patchbay::Browser,
    x: f32,
    y: f32,
    text: String,
    replace: bool,
}
impl Live {
    pub(super) fn repeat_dialog(&mut self) {
        if self.region_address().is_none() && self.audio_range().is_none() {
            self.status = crate::tr("Выберите аудиообласти или диапазон со звуком").into();
            return;
        }
        let p = self
            .pointer
            .unwrap_or_else(|| point(px(self.dimensions.0 / 2.), px(self.dimensions.1 / 2.)));
        self.float_at(
            Popup::Repeat,
            point(p.x - px(107.), p.y - px(30.)),
            "1.0".into(),
        );
    }
    fn count_repeats(f: &Floating) -> Option<f64> {
        let n = f.text.trim().replace(',', ".").parse::<f64>().ok()?;
        (1.0..=1_000_000.0).contains(&n).then_some(n)
    }
    fn apply_repeat(&mut self) {
        if let Some(times) = self.floating.as_ref().and_then(Self::count_repeats) {
            self.floating = None;
            self.repeat_audio(times);
        }
    }
    fn render_repeat(&self, cx: &Context<Self>, f: &Floating) -> Div {
        let valid = Self::count_repeats(f).is_some();
        let pos = point(
            px(f.x.clamp(0., (self.dimensions.0 - 216.).max(0.))),
            px(f.y.clamp(0., (self.dimensions.1 - 64.).max(0.))),
        );
        stack()
            .absolute()
            .left(pos.x)
            .top(pos.y)
            .w(px(215.))
            .h(px(63.))
            .p_1()
            .bg(dialog_style::raised(0x3d3d3d))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
            .child(
                row()
                    .h(px(25.))
                    .px_2()
                    .items_center()
                    .child(label(crate::tr("Количество копий"), INK).flex_1())
                    .child(
                        label(format!("{}▏", f.text), if valid { INK } else { 0xff8888 })
                            .bg(if f.replace {
                                dialog_style::selected(0x395f79)
                            } else {
                                dialog_style::entry(BLACK)
                            })
                            .w(px(72.))
                            .h(px(19.))
                            .overflow_hidden()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, _, cx| {
                                    if let Some(f) = v.floating.as_mut() {
                                        f.replace = true;
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            )
            .child(
                row()
                    .h(px(26.))
                    .items_center()
                    .gap_1()
                    .child(
                        btn(
                            cx,
                            "cancel-repeat",
                            crate::tr("Отмена"),
                            false,
                            |v, _, _| v.floating = None,
                        )
                        .h(px(21.))
                        .flex_1(),
                    )
                    .child(
                        btn(
                            cx,
                            "apply-repeat",
                            crate::tr("Продублировать"),
                            false,
                            |v, _, _| v.apply_repeat(),
                        )
                        .h(px(21.))
                        .flex_1()
                        .when(!valid, |b| b.opacity(0.45)),
                    ),
            )
    }
    pub(super) fn region_tags(&mut self, region: String, tags: String, at: Point<Pixels>) {
        self.float_at(Popup::ClipTags(region), at, tags);
    }
    pub(super) fn browser_location(&mut self, loc: Marker, range: bool, at: Point<Pixels>) {
        self.float_at(Popup::Location(loc, range), at, String::new());
    }
    pub(super) fn midi_menu(&mut self, pos: Point<Pixels>, at: i64) {
        self.float_at(Popup::MidiRegion(at), pos, String::new());
    }
    pub(super) fn rename_region(&mut self) {
        if let Some(c) = self.active_midi() {
            let pos = self.pointer.unwrap_or(self.menu_at);
            self.float_at(Popup::ClipName(c.id.clone()), pos, c.region_name.clone());
            return;
        }
        let Some((_, r, h)) = self.active_clip() else {
            self.status = crate::tr("Выберите аудиорегион").into();
            return;
        };
        if self.edit.objects().len() > 1 {
            self.status = crate::tr("Сначала выберите один регион").into();
            return;
        }
        let pos = point(self.menu_at.x + px(32.), self.menu_at.y + px(20.));
        self.float_at(Popup::ClipName(r.id.clone()), pos, h.name.clone())
    }
    pub(super) fn switch_menu(&mut self, id: String, solo: bool, at: Point<Pixels>) {
        self.float_at(Popup::Switch(id, solo), at, String::new());
    }
    pub(super) fn overview_menu(&mut self, top: bool, at: Point<Pixels>) {
        self.float_at(
            if top { Popup::Mini } else { Popup::Summary },
            at,
            String::new(),
        );
    }
    pub(super) fn mode_menu(&mut self, scope: bool, at: Point<Pixels>) {
        self.float_at(Popup::Modes(scope), at, String::new());
    }
    pub(super) fn playlists_at(&mut self, route: &str, pos: Point<Pixels>) {
        self.float_at(Popup::Playlists(route.to_owned()), pos, String::new());
    }
    fn take_name(s: &State) -> String {
        let names = s
            .music
            .console
            .iter()
            .flat_map(|r| r.playlists.iter().map(|p| p.name.as_str()))
            .collect::<std::collections::HashSet<_>>();
        (1..)
            .map(|i| format!("Дубль.{i}"))
            .find(|n| !names.contains(n.as_str()))
            .unwrap_or_default()
    }
    fn take_tracks(&self, scope: &str) -> Vec<String> {
        let selected = self.marked_lanes();
        self.state
            .iter()
            .flat_map(|s| &s.music.console)
            .filter(|r| {
                !r.playlists.is_empty()
                    && match scope {
                        "all" => true,
                        "armed" => self.armed_for(&r.id),
                        _ => selected.contains(&r.id),
                    }
            })
            .map(|r| r.id.clone())
            .collect()
    }
    pub(super) fn playlist_sets(&mut self) {
        let at = self.pointer.unwrap_or(point(px(300.), px(156.)));
        self.float_at(Popup::Sets(self.take_tracks("selected")), at, String::new());
    }
    pub(super) fn start_set(&mut self, scope: &str, mode: &'static str) {
        let tracks = self.take_tracks(scope);
        if tracks.is_empty() {
            self.status = crate::tr("Для плейлиста нужна аудио- или MIDI-дорожка").into();
            return;
        }
        let Some(s) = self.state.as_ref() else { return };
        let at = self.pointer.unwrap_or(point(px(300.), px(156.)));
        self.float_at(Popup::SetName(tracks, mode), at, Self::take_name(s));
    }
    fn sets_menu(&self, cx: &Context<Self>, tracks: &[String], f: &Floating) -> Div {
        let Some(s) = self.state.as_ref() else {
            return div();
        };
        let strips = s
            .music
            .console
            .iter()
            .filter(|r| tracks.contains(&r.id))
            .collect::<Vec<_>>();
        let mut rows = Vec::new();
        for (verb, mode, key) in [
            (crate::tr("Новый"), "new", "'"),
            (crate::tr("Копия"), "copy", ";"),
        ] {
            for (group, scope, modifiers) in [
                (crate::tr("все дорожки"), "all", "Ctrl+"),
                (crate::tr("готовые к записи"), "armed", "Ctrl+Alt+"),
                (crate::tr("выбранные"), "selected", ""),
            ] {
                let on = !self.take_tracks(scope).is_empty();
                rows.push(
                    pack()
                        .px_1()
                        .h(px(23.))
                        .flex_none()
                        .child(
                            label(format!("{verb}  ·  {group}"), if on { INK } else { MUTED })
                                .flex_1()
                                .truncate(),
                        )
                        .child(label(format!("{modifiers}Shift+{key}"), MUTED).text_size(px(11.)))
                        .when(on, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(dialog_style::hover(0x505456)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, _: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        v.floating = None;
                                        v.start_set(scope, mode);
                                        cx.notify();
                                    }),
                                )
                        }),
                );
            }
        }
        if let Some(first) = strips.first() {
            let mut add = |name: String, mode: &'static str, group: &str, active: bool| {
                let cmd = json!({"op":"console.playlists","tracks":tracks,"name":"","mode":mode,"group":group});
                rows.push(
                    pack()
                        .px_1()
                        .h(px(23.))
                        .flex_none()
                        .child(label(if active { "●" } else { "○" }, INK).w(px(18.)))
                        .child(label(name, INK).truncate().flex_1())
                        .cursor_pointer()
                        .hover(|d| d.bg(dialog_style::hover(0x505456)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.floating = None;
                                if !active {
                                    v.send(Action::Console(cmd.clone()));
                                }
                                cx.notify();
                            }),
                        ),
                );
            };
            add(
                crate::i18n::message(
                    "Первые плейлисты  ·  {}",
                    &[format_args!("{}", tracks.len())],
                ),
                "first",
                "",
                strips
                    .iter()
                    .all(|r| r.playlists.first().is_some_and(|p| p.active)),
            );
            for p in &first.playlists {
                if p.group.is_empty()
                    || !strips.iter().all(|r| {
                        r.playlists
                            .iter()
                            .filter(|t| t.group == p.group && t.writable)
                            .count()
                            == 1
                    })
                {
                    continue;
                }
                let active = strips
                    .iter()
                    .all(|r| r.playlists.iter().any(|t| t.group == p.group && t.active));
                add(
                    format!("{}  ·  {}", p.name, tracks.len()),
                    "use",
                    &p.group,
                    active,
                );
            }
        }
        let h = (rows.len() as f32 * 23.).min((self.dimensions.1 - 20.).clamp(46., 414.));
        stack()
            .absolute()
            .left(px(f.x.min(self.dimensions.0 - 336.).max(0.)))
            .top(px(f.y.min(self.dimensions.1 - h - 10.).max(0.)))
            .w(px(332.))
            .bg(dialog_style::raised(0x363637))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .p_1()
            .child(
                stack()
                    .id("playlists-sets")
                    .h(px(h))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }))
    }
    fn playlist_popup(&self, cx: &Context<Self>, route: &str, f: &Floating) -> Div {
        let Some(s) = self.state.as_ref() else {
            return div();
        };
        let Some(strip) = s.music.console.iter().find(|r| r.id == route) else {
            return div();
        };
        let Some(current) = strip.playlists.iter().find(|p| p.active) else {
            return div();
        };
        let mut rows = Vec::new();
        for p in &strip.playlists {
            rows.push((
                p.name.clone(),
                p.active,
                p.writable,
                "use",
                p.id.clone(),
                p.regions.to_string(),
            ));
        }
        for (caption, mode) in [
            (crate::tr("Переименовать…"), "rename"),
            (crate::tr("Создать плейлист…"), "new"),
            (crate::tr("Скопировать плейлист…"), "copy"),
            (crate::tr("Очистить текущий"), "clear"),
        ] {
            rows.push((
                caption.to_owned(),
                false,
                current.writable && (mode != "clear" || current.regions != 0),
                mode,
                current.id.clone(),
                String::new(),
            ));
        }
        // Editor::stamp_new_playlist starts with the translated Take.1.
        let suggested = Self::take_name(s);
        let height = (rows.len() as f32 * 21.).min((self.dimensions.1 - 20.).clamp(42., 420.));
        let at = point(px(f.x), px(f.y));
        let menu = stack().id("playlists").h(px(height)).overflow_y_scroll();
        stack().absolute().left(px(f.x.min(self.dimensions.0-184.).max(0.)))
            .top(px(f.y.min(self.dimensions.1-height-10.).max(0.))).w(px(182.)).p_1()
            .bg(dialog_style::raised(0x363637)).border_1().border_color(dialog_style::edge(BLACK)).when_some(dialog_style::current(), |b,_| b.rounded(px(7.))).shadow_lg().occlude()
            .child(menu.children(rows.into_iter().map(|(title,active,enabled,mode,playlist,count)|{
                let target=route.to_owned();
                let initial=if mode=="rename" {current.name.clone()} else {suggested.clone()};
                pack().h(px(21.)).flex_none().px_1()
                    .when(mode!="use" && mode!="copy",|r|r.border_t_1().border_color(dialog_style::edge(0x242424)))
                    .child(label(if active {"●"}else if mode=="use" {"○"}else{""},INK).w(px(15.)).text_size(px(10.)))
                    .child(label(title,if enabled{INK}else{MUTED}).truncate().flex_1().text_size(px(12.)))
                    .child(label(count,MUTED).pl_1().text_size(px(10.)))
                    .when(enabled,|r|r.cursor_pointer().hover(|r|r.bg(dialog_style::hover(0x50555a)))
                        .on_mouse_down(MouseButton::Left,cx.listener(move |v,_:&MouseDownEvent,_,cx|{
                            cx.stop_propagation();
                            v.floating=None;
                            if !active {
                                if mode=="use"||mode=="clear" {
                                    v.send(Action::Console(json!({"op":"console.playlist","mode":mode,"route":target,"playlist":playlist,"name":""})));
                                } else {
                                    v.float_at(Popup::PlaylistName(target.clone(),playlist.clone(),mode),at,initial.clone());
                                }
                            }
                            cx.notify();
                        })))
            })))
            .on_mouse_down_out(cx.listener(|v,_,_,cx| {v.floating=None;cx.notify();}))
    }
    pub(super) fn fold_popup(&mut self, route: &str, source: Option<&str>, pos: Point<Pixels>) {
        self.float_at(
            Popup::Fold(route.to_owned(), source.map(str::to_owned)),
            pos,
            String::new(),
        );
    }
    pub(super) fn toggle_freeze(&mut self, route: &str) {
        let Some(s) = self.state.as_ref() else { return };
        let Some(r) = s
            .music
            .console
            .iter()
            .find(|r| r.id == route && !r.bus && !r.midi_track)
        else {
            return;
        };
        if !s.snap.session.transport.stopped || s.punch.is_some() {
            self.status = crate::tr("Остановите транспорт перед заморозкой или разморозкой").into();
            return;
        }
        let enabled = !r.frozen;
        self.status = if enabled {
            crate::tr("Заморозка дорожки…")
        } else {
            crate::tr("Возвращаю исходный плейлист…")
        }
        .into();
        self.send(Action::Console(
            json!({"op":"console.freeze","route":route,"enabled":enabled}),
        ));
    }
    pub(super) fn track_popup(&mut self, route: &str, pos: Point<Pixels>) {
        if !self.selected_lane(route) {
            self.choose(route);
        }
        self.float_at(Popup::Track(route.to_owned()), pos, String::new());
    }
    pub(super) fn selection_popup(&mut self, pos: Point<Pixels>) {
        if let Some((a, b)) = self.edit.range {
            self.float_at(Popup::Selection(a, b), pos, String::new())
        }
    }
    pub(super) fn fade_menu(&mut self, input: bool, pos: Point<Pixels>) {
        self.float_at(Popup::Fade(input), pos, String::new());
    }
    pub(super) fn alias_popup(&mut self, route: &str, slot: &str, name: &str, pos: Point<Pixels>) {
        self.float_at(Popup::Alias(route.into(), slot.into()), pos, name.into());
    }
    pub(super) fn plugin_placement(&mut self, id: String, post: bool, at: Point<Pixels>) {
        if let Some(f) = &mut self.floating {
            f.menu = Popup::Picker(patchbay::Picker::Plugins(id, post));
        } else {
            self.pick(patchbay::Picker::Plugins(id, post), at);
        }
    }
    pub(super) fn repeat_automation(&mut self, route: String, pos: Point<Pixels>, query: String) {
        self.float_at(
            Popup::Picker(patchbay::Picker::Automation(route)),
            pos,
            query,
        );
        if let Some(f) = &mut self.floating {
            f.replace = false;
        }
    }
    pub(super) fn connections(&mut self, grid: Option<connections::Grid>) {
        if let Some(view) = grid {
            if self.connection_grid().is_none() {
                self.reset_modal()
            }
            self.float_at(
                Popup::Connections(view),
                point(px(0.), px(0.)),
                String::new(),
            );
        } else if self.connection_grid().is_some() {
            self.floating = None;
        }
    }
    pub(super) fn connection_grid(&self) -> Option<connections::Grid> {
        if let Popup::Connections(grid) = self.floating.as_ref()?.menu {
            Some(grid)
        } else {
            None
        }
    }
    pub(super) fn show_locate(&mut self) {
        self.float_at(Popup::Locate, point(px(385.), px(108.)), String::new());
    }
    pub(super) fn open_connections(&mut self, midi: bool) {
        self.connections(Some(connections::Grid::initial(midi)));
        self.send(Action::Ports);
    }
    pub(super) fn plugin_picker_status(&self) -> Option<Value> {
        if let Some(q) = &self.chain_queue {
            return Some(q.status(self.state.as_ref()?, &self.views.current));
        }
        let f = self.floating.as_ref()?;
        let Popup::Picker(patchbay::Picker::Plugins(_, _)) = &f.menu else {
            return None;
        };
        Some(f.plugins.status(
            &f.text,
            &self.state.as_ref()?.music.effects,
            &self.views.current,
        ))
    }
    pub(super) fn pick(&mut self, menu: patchbay::Picker, pos: Point<Pixels>) {
        self.float_at(Popup::Picker(menu), pos, String::new());
    }
    fn float_at(&mut self, menu: Popup, pos: Point<Pixels>, text: String) {
        self.menu = None;
        self.menu_sample = None;
        let plugins = if matches!(menu, Popup::Picker(patchbay::Picker::Plugins(..)))
            && let Some(s) = self.state.as_ref()
        {
            patchbay::Browser::with_catalog(&s.music.effects)
        } else {
            patchbay::Browser::default()
        };
        self.floating = Some(Floating {
            menu,
            plugins,
            x: pos.x.into(),
            y: pos.y.into(),
            text,
            replace: true,
        });
    }
    pub(super) fn vca_menu(&mut self, id: &str, at: Point<Pixels>, edit: bool) {
        self.float_at(Popup::Vca(id.to_owned(), edit), at, String::new());
    }
    pub(super) fn rename_vca(&mut self, id: &str, name: &str, at: Point<Pixels>) {
        self.float_at(Popup::Rename(id.into()), at, name.to_owned());
    }
    pub(super) fn rename_route(&mut self, id: &str, at: Point<Pixels>) {
        if let Some(r) = self
            .state
            .as_ref()
            .and_then(|s| s.music.console.iter().find(|r| r.id == id))
        {
            self.float_at(Popup::Rename(id.into()), at, r.name.clone());
        }
    }
    fn nudge(&mut self, next: bool) {
        if let Some(s) = &self.state {
            let axis = Axis::new(&s.music, s.model.rate);
            let session = &s.snap.session;
            let grid = self.views.current.timing.grid_for(axis);
            self.send(Action::Seek(
                self.anchors
                    .grid(grid, axis)
                    .adjacent(session.transport.sample, next)
                    .clamp(0, session.end.max(0)),
            ))
        }
    }
    pub(super) fn mini_label(s: &State, clock_mode: Clock, at: i64) -> (i64, String) {
        let axis = Axis::new(&s.music, s.model.rate);
        // As in MiniTimeline::render, move the tick itself to the bar line.
        if clock_mode == Clock::Bbt && axis.simple {
            let (at, bar) = axis.nearest_bar(at);
            return (at, format!("{bar}|00|00"));
        }
        let label = match clock_mode {
            Clock::Timecode => axis.timecode(at),
            Clock::Samples => at.to_string(),
            Clock::Seconds => crate::i18n::message("{} с", &[format_args!("{}", at / axis.rate)]),
            _ => format!("{:02}:{:02}", at / axis.rate / 60, at / axis.rate % 60),
        };
        (at, label)
    }
    pub(super) fn clock_text(&self, s: &State, mode: Clock) -> (i64, String) {
        let transport = &s.snap.session.transport;
        let a = transport.analysis.as_ref();
        let b = a.map_or([1, 1, 0], |a| a.bbt);
        let tc = a.map_or([0; 4], |a| a.tc);
        let at = self.visible_head(transport.sample);
        let text = match mode {
            Clock::Timecode if at != transport.sample => {
                Axis::new(&s.music, s.model.rate).timecode(at)
            }
            Clock::Bbt => format!("{:03}|{:02}|{:04}", b[0], b[1], b[2]),
            Clock::Timecode => format!(
                "{}{:02}:{:02}:{:02}{}{:02}",
                if at + s.music.offset < 0 { "−" } else { "" },
                tc[0],
                tc[1],
                tc[2],
                if s.music.drop { ";" } else { ":" },
                tc[3]
            ),
            Clock::Minutes => clock(at as u64, s.model.rate),
            Clock::Seconds => format!("{:.3}", at as f64 / f64::from(s.model.rate)),
            Clock::Samples => at.to_string(),
        };
        (at, text)
    }
    pub(super) fn clock_face(
        &self,
        cx: &Context<Self>,
        s: &State,
        n: usize,
        width: f32,
        tiny: bool,
    ) -> Div {
        let (at, text) = self.clock_text(s, self.views.current.timing.clocks[n]);
        let copy = text.clone();
        let font = (width * 1.52 / text.chars().count() as f32).min(if tiny { 16. } else { 19. });
        label(text, 0x86d32b)
            .bg(dialog_style::entry(BLACK))
            .text_center()
            .rounded(px(2.))
            .w(px(width))
            .text_size(px(font))
            .h(px(25.))
            .line_height(px(25.))
            .font_family("DejaVu Sans Mono")
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.float_at(Popup::Clock(n), e.position, copy.clone());
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    v.float_at(Popup::Locate, e.position, at.to_string());
                    cx.notify();
                }),
            )
    }
    pub(super) fn cinema_grid(&self, cx: &Context<Self>, s: &State, p: Layout) -> Div {
        let g = p.timing.grid_for(Axis::new(&s.music, s.model.rate));
        label(format!("{}  ▾", g.label()), self.colors().text)
            .w(px(90.))
            .h(px(29.))
            .line_height(px(29.))
            .text_center()
            .bg(rgb(self.colors().panel))
            .border_1()
            .border_color(rgb(self.colors().edge))
            .rounded(px(6.))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    v.float_at(Popup::Grids, e.position, String::new());
                    cx.notify();
                }),
            )
    }
    pub(super) fn grid_tools(&self, cx: &Context<Self>, s: &State, p: Layout, w: f32) -> Div {
        let t = p.timing;
        let g = t.grid_for(Axis::new(&s.music, s.model.rate));
        pack()
            .child(tool(
                cx,
                "snap",
                if w > 1460. {
                    crate::tr("Прилипание")
                } else {
                    "⛶"
                },
                t.snap,
                |v, _, _| v.change(|p| p.timing.snap = !p.timing.snap),
            ))
            .child(
                field(format!("{} ▾", g.label()))
                    .w(px(if w > 1460. { 91. } else { 80. }))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, e: &MouseDownEvent, _, cx| {
                            v.float_at(Popup::Grids, e.position, String::new());
                            cx.notify();
                        }),
                    ),
            )
            .when(w > 1510., |b| {
                b.child(tool(cx, "grid-back", "❮", false, |v, _, _| {
                    v.nudge_target(false, false)
                }))
                .child(self.nudge_clock(cx, s, t))
                .child(tool(cx, "grid-next", "❯", false, |v, _, _| {
                    v.nudge_target(true, false)
                }))
            })
    }

    fn add_bounds(&self, frame: i64, range: bool) -> Option<(i64, i64)> {
        if !range {
            return Some((frame, frame));
        }
        if let Some(bounds) = self.edit.range {
            return Some(bounds);
        }
        let s = self.state.as_ref()?;
        let limit = s.snap.session.end;
        let length = i64::from(s.model.rate).min(limit);
        let x = frame.min(limit - length);
        (length > 0).then_some((x, x + length))
    }
    pub(super) fn begin_add(&mut self, frame: i64, range: bool, pos: Point<Pixels>) {
        if let Some((a, b)) = self.add_bounds(frame, range) {
            let label = if range {
                crate::tr("Диапазон")
            } else {
                crate::tr("Метка")
            };
            let n = self.state.as_ref().map_or(0, |s| {
                if range {
                    s.music.ranges.len()
                } else {
                    s.music.markers.len()
                }
            });
            self.float_at(Popup::Name(None, a, b), pos, format!("{label} {}", n + 1));
        }
    }
    pub(super) fn hop(&mut self, range: bool, next: bool) {
        self.hop_type(range, next, None)
    }
    fn hop_type(&mut self, range: bool, next: bool, kind: Option<MarkerKind>) {
        if let Some(s) = &self.state {
            let here = s.snap.session.transport.sample;
            let marks = if range {
                &s.music.ranges
            } else {
                &s.music.markers
            };
            let t = marks
                .iter()
                .filter(|m| kind.is_none_or(|k| k == m.kind))
                .map(|m| m.frame)
                .filter(|x| if next { *x > here } else { *x < here })
                .min_by_key(|x| x.abs_diff(here));
            if let Some(t) = t {
                self.send(Action::Seek(t));
            }
        }
    }
    pub(super) fn timing_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let Some(mut f) = self.floating.take() else {
            // Alt+Shift+S is already the film split command.
            if k.modifiers.alt
                && k.modifiers.shift
                && !ctrl
                && matches!(key, "f" | "а")
                && self.gesture.is_none()
                && self.inspector.is_none()
            {
                self.rta.toggle();
                cx.notify();
                return true;
            }
            if k.modifiers.alt
                && !k.modifiers.shift
                && !ctrl
                && matches!(key, "b" | "и" | "l" | "д" | "k" | "л")
                && self.gesture.is_none()
                && self.inspector.is_none()
            {
                if matches!(key, "k" | "л") {
                    self.keys.panel.visible = !self.keys.panel.visible;
                } else if matches!(key, "l" | "д") {
                    self.locations.visible = !self.locations.visible;
                } else {
                    self.meterbridge.visible = !self.meterbridge.visible;
                }
                cx.notify();
                return true;
            }
            if k.modifiers.alt
                && k.modifiers.shift
                && !ctrl
                && matches!(key, "a" | "ф" | "m" | "ь")
                && self.gesture.is_none()
                && self.inspector.is_none()
            {
                self.open_connections(matches!(key, "m" | "ь"));
                return true;
            }
            if ctrl
                && !k.modifiers.shift
                && !k.modifiers.alt
                && matches!(key, "up" | "down")
                && matches!(
                    self.views.current.page,
                    Page::Editor | Page::Mixer | Page::Split
                )
                && self.menu.is_none()
                && self.gesture.is_none()
            {
                self.shift_tracks(key);
                return true;
            }
            if !matches!(self.views.current.page, Page::Editor | Page::Split)
                || self.menu.is_some()
                || self.gesture.is_some()
            {
                return false;
            }
            match (ctrl, k.modifiers.shift, k.modifiers.alt, key) {
                (true, true, false, "l" | "д") => {
                    self.open_finder();
                    return true;
                }
                (false, true, false, "b" | "и") => {
                    self.toggle_track_record();
                    return true;
                }
                (false, false, true, "s" | "ы") => {
                    self.switch_selected(true);
                    return true;
                }
                _ => (),
            }
            if self.nudge_key(k) {
                return true;
            }
            if k.modifiers.shift || matches!(key, ":" | "\"" | "colon" | "quotedbl") {
                let mode = match key {
                    "semicolon" | ";" | ":" | "colon" | "ж" => Some("copy"),
                    "apostrophe" | "'" | "\"" | "quotedbl" | "э" => Some("new"),
                    _ => None,
                };
                if let Some(mode) = mode
                    && (!k.modifiers.alt || ctrl)
                {
                    self.start_set(
                        if ctrl && k.modifiers.alt {
                            "armed"
                        } else if ctrl {
                            "all"
                        } else {
                            "selected"
                        },
                        mode,
                    );
                    return true;
                }
            }
            if k.modifiers.alt
                && k.modifiers.shift
                && !ctrl
                && matches!(key, "c" | "с")
                && !self.views.current.lab_keys
            {
                self.start_bounce(true, false);
                return true;
            }
            if k.modifiers.alt {
                return false;
            }
            match key {
                "b" | "и" | "4" if !ctrl => self.change(|p| p.timing.snap = !p.timing.snap),
                "5" | "6" if !ctrl && !k.modifiers.shift => {
                    let next = key == "6";
                    self.change(|p| {
                        let i = GRIDS
                            .iter()
                            .position(|(g, _)| *g == p.timing.grid)
                            .unwrap_or_default();
                        let j = if next { i + 1 } else { i + GRIDS.len() - 1 };
                        p.timing.grid = GRIDS[j % GRIDS.len()].0;
                    });
                }
                _ if !ctrl => return false,
                "comma" | "," | "period" | "." => self.nudge(matches!(key, "." | "period")),
                "bracketleft" | "[" | "bracketright" | "]" => {
                    self.hop(k.modifiers.shift, matches!(key, "]" | "bracketright"))
                }
                "m" | "ь" => {
                    let t = self
                        .state
                        .as_ref()
                        .map_or(0, |s| s.snap.session.transport.sample);
                    self.begin_add(t, k.modifiers.shift, point(px(305.), px(173.)));
                }
                _ => return false,
            }
            return true;
        };
        if let Popup::Properties(panel) = &f.menu
            && panel.fx_open()
        {
            self.floating = Some(f);
            self.fx_key(k, cx);
            return true;
        }
        if key == "escape" {
            return true;
        }
        if matches!(f.menu, Popup::Find(_))
            && !matches!(key, "enter" | "return")
            && self.finder_key(&mut f, key)
        {
            self.floating = Some(f);
            return true;
        }
        if let Popup::Pins(ref mut panel) = f.menu {
            let action = match key {
                "z" | "я" if ctrl => Some(if k.modifiers.shift {
                    Action::Redo
                } else {
                    Action::Undo
                }),
                "f5" => Some(Action::Ports),
                _ if !ctrl && !k.modifiers.alt && panel.navigate(key) => None,
                _ => return true,
            };
            self.floating = Some(f);
            if let Some(action) = action {
                self.send(action);
            }
            cx.notify();
            return true;
        }
        if let Popup::Bundles(ref mut panel) = f.menu {
            if key != "f5" {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if key == "f5" {
                self.send(Action::Ports);
            }
            return true;
        }
        if let Popup::Connections(grid) = f.menu {
            grid.key(self, k);
            return true;
        }
        if matches!(&f.menu, Popup::Group(_)) {
            self.group_key(f, k, cx);
            return true;
        }
        if matches!(&f.menu, Popup::Color(_) | Popup::Comment(_)) {
            self.info_key(f, k, cx);
            return true;
        }
        if let Popup::TimeFx(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return");
            if !enter {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if enter {
                self.apply_timefx();
            }
            return true;
        }
        if let Popup::Properties(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return");
            if !enter {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if enter {
                self.apply_properties();
            }
            return true;
        }
        if let Popup::Nudge(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return" | "kp_enter");
            if !enter {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if enter {
                self.apply_nudge();
            }
            return true;
        }
        if let Popup::Onsets(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return");
            let apply = panel.analyzed();
            if !enter {
                panel.key(k);
            }
            self.floating = Some(f);
            if enter {
                self.run_onsets(apply);
            }
            return true;
        }
        if let Popup::Silence(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return");
            if !enter {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if enter {
                self.apply_silence();
            }
            return true;
        }
        if let Popup::Normalize(ref mut panel) = f.menu {
            let enter = matches!(key, "enter" | "return");
            if !enter {
                panel.key(k, cx);
            }
            self.floating = Some(f);
            if enter {
                self.apply_level_targets();
            }
            return true;
        }
        if let Popup::Point(ref mut editor) = f.menu {
            if let Some(action) = editor.key(k, cx) {
                self.send(action);
            } else {
                self.floating = Some(f);
            }
            return true;
        }
        if !matches!(
            f.menu,
            Popup::Name(..)
                | Popup::Find(_)
                | Popup::Repeat
                | Popup::Bounce(_)
                | Popup::Rename(_)
                | Popup::PlaylistName(..)
                | Popup::SetName(..)
                | Popup::ClipName(_)
                | Popup::ClipTags(_)
                | Popup::MixName(..)
                | Popup::Locate
                | Popup::Alias(..)
                | Popup::Picker(patchbay::Picker::Inline(..))
                | Popup::Picker(patchbay::Picker::Automation(..))
                | Popup::Picker(patchbay::Picker::Plugins(..))
        ) {
            return true;
        }
        let plugins = matches!(f.menu, Popup::Picker(patchbay::Picker::Plugins(..)));
        if ctrl
            && matches!(key, "enter" | "return")
            && let Popup::Picker(patchbay::Picker::Plugins(id, post)) = &f.menu
        {
            self.choose_chain(id.clone(), *post, f.text);
            return true;
        }
        if plugins
            && let Some(s) = self.state.as_ref()
            && f.plugins
                .step(&f.text, &s.music.effects, &self.views.current, key)
        {
            self.floating = Some(f);
            return true;
        }
        let previous = plugins.then(|| f.text.clone());
        if matches!(f.menu, Popup::Repeat) && matches!(key, "up" | "down" | "pageup" | "pagedown") {
            let step = match key {
                "up" => 1.,
                "down" => -1.,
                "pageup" => 5.,
                _ => -5.,
            };
            f.text = (Self::count_repeats(&f).unwrap_or(1.) + step)
                .clamp(1., 1_000_000.)
                .to_string();
            f.replace = true;
        } else if matches!(key, "enter" | "return") {
            let name = f.text.trim();
            match &f.menu {
                Popup::Find(i) => {
                    if self.find_route(&f.text, *i, "reveal").is_err() {
                        self.floating = Some(f);
                    }
                    return true;
                }
                Popup::Bounce(_) => {
                    self.floating = Some(f);
                    self.submit_bounce();
                    return true;
                }
                Popup::Repeat => {
                    self.floating = Some(f);
                    self.apply_repeat();
                    return true;
                }
                Popup::MixName(slot, rename) if !name.is_empty() && name.len() <= 128 => {
                    let op = if *rename {
                        "console.mix_rename"
                    } else {
                        "console.mix_store"
                    };
                    self.send(Action::Console(json!({"op":op,"slot":slot,"name":name})));
                    return true;
                }
                Popup::Alias(route, slot) => {
                    self.send(Action::Console(
                        json!({"op":"console.alias","route":route,"slot":slot,"name":name}),
                    ));
                    return true;
                }
                Popup::Picker(patchbay::Picker::Inline(id, slot)) => {
                    if let Some(fx) = self.inline_slot(id, slot)
                        && let Some(p) = fx.controls.iter().find(|p| inspector::matches(p, name))
                    {
                        self.change_inline(id, slot, inline::Change::Toggle(p.index));
                        return true;
                    }
                }
                Popup::Picker(patchbay::Picker::Automation(id)) => {
                    if let Some(route) = self
                        .state
                        .as_ref()
                        .and_then(|s| s.music.console.iter().find(|r| r.id == *id))
                        && let Some((key, _)) = self.sorted_controls(route, name).into_iter().next()
                    {
                        let on = !self.views.tracks.automation(id).contains(&key);
                        if let Err(message) = self.show_fx_lane(id, key, on) {
                            self.status = message;
                        }
                        return true;
                    }
                }
                Popup::Picker(patchbay::Picker::Plugins(id, post)) => {
                    if self.apply_effect(id, *post, name, f.plugins.index) {
                        return true;
                    }
                }
                Popup::ClipTags(region) => {
                    self.send(Action::Clip(
                        json!({"op":"clip.tags","region":region,"tags":name}),
                    ));
                    return true;
                }
                Popup::ClipName(region) if !name.is_empty() => {
                    if self
                        .state
                        .as_ref()
                        .is_some_and(|s| s.music.clips.iter().any(|c| c.id == *region))
                    {
                        self.send(Action::Music(
                            json!({"op":"music.rename","clip":region,"name":name}),
                        ));
                        return true;
                    }
                    self.send(Action::Clip(
                        json!({"op":"clip.rename","region":region,"name":name}),
                    ));
                    return true;
                }
                Popup::SetName(tracks, mode) if !name.is_empty() => {
                    self.send(Action::Console(json!({"op":"console.playlists","tracks":tracks,"mode":mode,"group":"","name":name})));
                    return true;
                }
                Popup::PlaylistName(route, playlist, mode) if !name.is_empty() => {
                    self.send(Action::Console(json!({"op":"console.playlist","mode":mode,"route":route,"playlist":playlist,"name":name})));
                    return true;
                }
                Popup::Rename(route) if !name.is_empty() => {
                    if let Some(number) = vca::number(route) {
                        self.send(Action::Console(
                            json!({"op":"console.vca_rename","number":number,"name":name}),
                        ));
                        return true;
                    }
                    self.send(Action::Console(
                        json!({"op":"console.rename","route":route,"name":name}),
                    ));
                    return true;
                }
                Popup::Name(id, a, b) if !name.is_empty() => {
                    self.send(Action::Music(if let Some(id) = id {
                        json!({"op":"location.rename","id":id,"name":name})
                    } else {
                        json!({"op":"location.add","name":name,"start":a,"end":b})
                    }));
                    return true;
                }
                Popup::Locate => {
                    if let Ok(t) = name.parse::<i64>()
                        && self
                            .state
                            .as_ref()
                            .is_some_and(|s| (0..=s.snap.session.end).contains(&t))
                    {
                        self.send(Action::Seek(t));
                        return true;
                    }
                    self.status = crate::tr("Введите позицию в сэмплах внутри сессии").into();
                }
                _ => (),
            }
        } else if ctrl && matches!(key, "a" | "ф") {
            f.replace = true;
        } else if matches!(key, "backspace" | "delete") {
            if f.replace {
                f.text.clear();
            } else {
                f.text.pop();
            }
            f.replace = false;
        } else {
            let input = if ctrl && matches!(key, "v" | "м") {
                cx.read_from_clipboard().and_then(|i| i.text())
            } else if ctrl || k.modifiers.alt {
                None
            } else if key == "space" {
                Some(" ".to_string())
            } else {
                k.key_char
                    .clone()
                    .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
            };
            if let Some(text) = input {
                let mut chars = text
                    .chars()
                    .filter(|c| {
                        !c.is_control() && (!matches!(f.menu, Popup::Locate) || c.is_ascii_digit())
                    })
                    .peekable();
                if chars.peek().is_some() {
                    if f.replace {
                        f.text.clear();
                    }
                    f.replace = false;
                    f.text
                        .extend(chars.take(128usize.saturating_sub(f.text.chars().count())));
                }
            }
        }
        if previous.as_ref().is_some_and(|text| text != &f.text) {
            f.plugins.index = 0;
            f.plugins.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.floating = Some(f);
        true
    }
    pub(super) fn timing_popup(&self, cx: &Context<Self>, f: &Floating) -> Div {
        let t = self.views.current.timing;
        let mut choices = Vec::new();
        let mut input = None;
        let mut entry =
            |title: &'static str, tick: bool, action: Choice| choices.push((title, tick, action));
        match &f.menu {
            Popup::Fold(route, source) => {
                let current = self
                    .state
                    .as_ref()
                    .and_then(|s| {
                        s.music
                            .console
                            .iter()
                            .find(|r| Some(&r.id) == source.as_ref())
                    })
                    .and_then(|r| foldback::link(r, route));
                let targets = source
                    .as_ref()
                    .map_or_else(|| self.marked_lanes(), |id| vec![id.clone()]);
                let assign = |mode: &str| {
                    Choice::Console(
                        json!({"op":"console.foldback","route":route,"tracks":targets,"mode":mode}),
                    )
                };
                if let Some(send) = current {
                    entry(crate::tr("До фейдера"), !send.post, assign("pre"));
                    entry(crate::tr("После фейдера"), send.post, assign("post"));
                    entry(crate::tr("Убрать посыл"), false, assign("remove"));
                } else if source.is_none() {
                    entry(
                        crate::tr("Назначить выбранным дорожкам (до фейдера)"),
                        false,
                        assign("pre"),
                    );
                    entry(
                        crate::tr("Назначить выбранным дорожкам (после фейдера)"),
                        false,
                        assign("post"),
                    );
                    for (label, mode) in [
                        (
                            crate::tr("Скопировать фейдеры дорожек и шин в посылы"),
                            "copy",
                        ),
                        (crate::tr("Установить посылы на −∞ дБ"), "silent"),
                        (crate::tr("Установить посылы на 0 дБ"), "unity"),
                    ] {
                        entry(
                            label,
                            false,
                            Choice::Console(
                                json!({"op":"console.foldback_mix","route":route,"mode":mode}),
                            ),
                        );
                    }
                } else {
                    return div();
                }
            }
            Popup::Vca(route, edit) => {
                return self.vca_popup(cx, route, point(px(f.x), px(f.y)), *edit);
            }
            Popup::Switch(id, solo) => {
                let Some(r) = self
                    .state
                    .as_ref()
                    .and_then(|s| s.music.console.iter().find(|r| &r.id == id))
                else {
                    return div();
                };
                if *solo {
                    entry(
                        crate::tr("Изолировать соло"),
                        r.isolate,
                        Choice::Console(
                            json!({"op":"console.isolate","route":id,"enabled":!r.isolate}),
                        ),
                    );
                    entry(
                        crate::tr("Заблокировать соло"),
                        r.safe,
                        Choice::Console(json!({"op":"console.safe","route":id,"enabled":!r.safe})),
                    );
                } else {
                    for (title, name, bit) in [
                        (crate::tr("Посылы префейдера"), "pre", 1),
                        (crate::tr("Посылы постфейдера"), "post", 2),
                        (crate::tr("Контрольные выходы"), "listen", 4),
                        (crate::tr("Главные выходы"), "main", 8),
                        ("Surround Send", "surround", 16),
                    ] {
                        let on = r.mute_points & bit != 0;
                        entry(
                            title,
                            on,
                            Choice::Console(
                                json!({"op":"console.mute_point","route":id,"point":name,"enabled":!on}),
                            ),
                        );
                    }
                }
            }
            Popup::Point(editor) => return editor.render(self, cx, f),
            Popup::Bounce(panel) => return self.render_bounce(cx, f, panel),
            Popup::Repeat => return self.render_repeat(cx, f),
            Popup::Normalize(panel) => return panel.render(self, cx, f),
            Popup::Onsets(panel) => return panel.render(self, cx, f),
            Popup::Nudge(panel) => return panel.render(self, cx, f),
            Popup::Properties(panel) => return panel.render(self, cx, f),
            Popup::Silence(panel) => return panel.render(self, cx, f),
            Popup::TimeFx(panel) => return panel.render(self, cx, f),
            Popup::Pins(panel) => return panel.render(self, cx),
            Popup::Bundles(panel) => return panel.render(self, cx),
            Popup::Alias(..) => input = Some(crate::tr("Подпись · очистить для сброса").into()),
            Popup::ClipTags(_) => input = Some(crate::tr("Метки области").into()),
            Popup::MidiRegion(at) => {
                use midi_region::Command::*;
                let Some(c) = self.active_midi() else {
                    return div();
                };
                let mut item = |title, tick, cmd| entry(title, tick, Choice::Midi(cmd, *at));
                item(crate::tr("Открыть в piano roll"), false, Roll);
                if !c.locked {
                    item(crate::tr("Переименовать…    Alt+9"), false, Rename);
                    item(crate::tr("Заглушить    M"), c.muted, Mute);
                    item(crate::tr("Непрозрачная область"), c.opaque, Opacity);
                    item(crate::tr("Закрепить позицию"), c.position_locked, Lock);
                    if !c.position_locked {
                        if c.frame < *at && *at < c.end_frame {
                            item(crate::tr("Разрезать здесь    S"), false, Split);
                            item(crate::tr("Обрезать начало    J"), false, Left);
                            item(crate::tr("Обрезать конец    K"), false, Right);
                        }
                        item(crate::tr("Независимая копия    Ctrl+D"), false, Duplicate);
                        item(crate::tr("Связанный повтор    Ctrl+Shift+D"), false, Link);
                        item(crate::tr("Удалить    Delete"), false, Delete);
                    }
                }
                entry(
                    crate::tr("Прослушать    H"),
                    false,
                    Choice::Audition(c.frame, c.end_frame),
                );
                entry(
                    crate::tr("Масштаб по области"),
                    false,
                    Choice::ZoomRange(c.frame, c.end_frame),
                );
            }
            Popup::ClipName(_) => input = Some(crate::tr("Название области").into()),
            Popup::MixName(n, _) => {
                input = Some(crate::i18n::message(
                    "Название сцены микшера · {n}",
                    &[format_args!("{n}")],
                ))
            }
            Popup::MixMenu(n) => {
                entry(crate::tr("Сохранить"), false, Choice::Mix(*n, 0));
                if self.stored_mix(*n) {
                    entry(crate::tr("Очистить"), false, Choice::Mix(*n, 1));
                    entry(crate::tr("Переименовать"), false, Choice::Mix(*n, 2));
                    entry(
                        crate::tr("Восстановить в выбранных дорожках"),
                        false,
                        Choice::Mix(*n, 3),
                    );
                }
            }
            Popup::LayerView(id) => {
                let stacked = self.views.tracks.stacked(id);
                entry(
                    crate::tr("Перекрывают друг друга"),
                    !stacked,
                    Choice::Track(id.clone(), 10),
                );
                entry(
                    crate::tr("В стопке"),
                    stacked,
                    Choice::Track(id.clone(), 11),
                );
            }
            Popup::Height(id) => {
                let current = self.views.tracks.height(id);
                for (i, (caption, n)) in strip_info::HEIGHTS.iter().enumerate() {
                    let caption = crate::tr(caption);
                    entry(
                        caption,
                        current.unwrap_or(0) == *n,
                        Choice::Track(id.clone(), 20 + i),
                    );
                }
            }
            Popup::Color(_) | Popup::Comment(_) => return self.strip_info(cx, f),
            Popup::Group(g) => return self.group_form(cx, f, g),
            Popup::Track(id) => {
                if let Some((s, r)) = self
                    .state
                    .as_ref()
                    .and_then(|s| s.music.console.iter().find(|r| r.id == *id).map(|r| (s, r)))
                {
                    let mut add = |name, i| entry(name, false, Choice::Track(id.clone(), i));
                    add(crate::tr("Цвет…"), 12);
                    add(crate::tr("Комментарии…"), 13);
                    add(crate::tr("Входы…"), 1);
                    add(crate::tr("Выходы…"), 2);
                    if !r.master {
                        add(crate::tr("Высота                ▸"), 6);
                    }
                    if s.model.tracks.iter().any(|t| t.id == *id) {
                        add(crate::tr("Слои                   ▸"), 9);
                    }
                    if !r.playlists.is_empty() {
                        add(crate::tr("Плейлист…"), 8);
                    }
                    if s.shapes.lanes.contains_key(id) {
                        add(crate::tr("Автоматизация фейдера"), 5);
                    }
                    add(crate::tr("Добавить плагин…"), 3);
                    add(crate::tr("Цепочка обработки"), 4);
                    add(crate::tr("Переименовать…"), 0);
                    if !r.master {
                        add(crate::tr("Поднять      Ctrl+↑"), 14);
                        add(crate::tr("Опустить     Ctrl+↓"), 15);
                        add(crate::tr("Группа…"), 16);
                        add(crate::tr("Скрыть дорожку"), 7);
                        add(crate::tr("Продублировать…"), 17);
                        entry(
                            crate::tr("Активно"),
                            r.active,
                            Choice::Track(id.clone(), 18),
                        );
                        entry(crate::tr("Удалить…"), false, Choice::Track(id.clone(), 19));
                        if !r.midi_track
                            && !r.bus
                            && (r.frozen || r.playlists.iter().any(|p| p.active && p.regions > 0))
                        {
                            entry(
                                if r.frozen {
                                    crate::tr("Разморозить")
                                } else {
                                    crate::tr("Заморозить")
                                },
                                false,
                                Choice::Track(id.clone(), 26),
                            );
                        }
                    }
                }
            }
            Popup::Selection(a, b) => {
                entry(crate::tr("В начало выделения"), false, Choice::Seek(*a));
                entry(crate::tr("В конец выделения"), false, Choice::Seek(*b));
                entry(
                    crate::tr("Приблизить выделение"),
                    false,
                    Choice::ZoomRange(*a, *b),
                );
                if !self.edit.is_automation() {
                    if !self.audio_lanes().is_empty() {
                        entry(crate::tr("Анализ громкости…"), false, Choice::Measure);
                        entry(crate::tr("Спектральный анализ…"), false, Choice::Spectrum);
                    }
                    entry(
                        crate::tr("Анализ и нормализация мастера…"),
                        false,
                        Choice::AnalyzeMaster,
                    );
                }
                entry(
                    crate::tr("Добавить диапазон…"),
                    false,
                    Choice::Add(*a, true),
                );
                entry(crate::tr("Снять выделение"), false, Choice::ClearRange);
                if self.audio_range().is_some() {
                    entry(
                        crate::tr("Разрезать все слои   S"),
                        false,
                        Choice::Interval("split"),
                    );
                    entry(
                        crate::tr("Заглушить все слои"),
                        false,
                        Choice::Interval("mute"),
                    );
                    entry(
                        crate::tr("Вернуть звук всех слоёв"),
                        false,
                        Choice::Interval("unmute"),
                    );
                    entry(
                        crate::tr("Очистить все слои   Del"),
                        false,
                        Choice::Interval("delete"),
                    );
                    entry(
                        crate::tr("Копировать аудио   Ctrl+C"),
                        false,
                        Choice::CopyAudio(false),
                    );
                    entry(
                        crate::tr("Вырезать аудио   Ctrl+X"),
                        false,
                        Choice::CopyAudio(true),
                    );
                }
                if !self.audio_lanes().is_empty() {
                    entry(crate::tr("Вставить время"), false, Choice::Time("insert"));
                    entry(
                        crate::tr("Удалить время со сдвигом"),
                        false,
                        Choice::Time("delete"),
                    );
                    entry(
                        crate::tr("Переход по выделению   /"),
                        false,
                        Choice::Time("fade"),
                    );
                    entry(
                        crate::tr("Дублировать   Ctrl+D"),
                        false,
                        Choice::Time("repeat"),
                    );
                    entry(
                        crate::tr("Продублировать…   Alt+D"),
                        false,
                        Choice::Time("copies"),
                    );
                }
                if self.edit.is_automation()
                    || self
                        .active_clip()
                        .is_some_and(|(_, r, _)| r.start <= *a && *b <= r.start + r.length)
                {
                    for (mode, label) in [
                        ("copy", crate::tr("Копировать огибающую")),
                        ("cut", crate::tr("Вырезать огибающую")),
                        ("delete", crate::tr("Удалить точки на участке")),
                        ("paste", crate::tr("Вставить огибающую в начало")),
                    ] {
                        entry(label, false, Choice::Splice(mode));
                    }
                }
                if self.audio_range().is_some() && self.edit.spans().len() == 1 {
                    entry(
                        crate::tr("Объединить…   Alt+Shift+C"),
                        false,
                        Choice::Bounce(true, false),
                    );
                    entry(
                        crate::tr("Объединить с обработкой…"),
                        false,
                        Choice::Bounce(true, true),
                    );
                    entry(crate::tr("Свести…"), false, Choice::Bounce(false, false));
                    entry(
                        crate::tr("Свести с обработкой…"),
                        false,
                        Choice::Bounce(false, true),
                    );
                }
                entry(
                    crate::tr("Экспортировать диапазон…"),
                    false,
                    Choice::Time("export"),
                );
                entry(
                    crate::tr("Воспроизвести   Alt+Пробел"),
                    false,
                    Choice::Time("once"),
                );
                entry(
                    crate::tr("Задать петлю   ]"),
                    false,
                    Choice::Time("set_loop"),
                );
                entry(
                    crate::tr("Границы врезки   ["),
                    false,
                    Choice::Time("set_punch"),
                );
            }
            Popup::Fade(input) => {
                entry(
                    if self.fade_enabled(*input) {
                        crate::tr("Отключить фейд")
                    } else {
                        crate::tr("Включить фейд")
                    },
                    false,
                    Choice::Fade(*input, edit::PRESETS.len()),
                );
                for (i, (id, title)) in edit::PRESETS.iter().enumerate().skip(1) {
                    let title = crate::tr(title);
                    entry(
                        title,
                        self.edit.status()["fade"] == *id,
                        Choice::Fade(*input, i),
                    );
                }
                entry(
                    if *input {
                        crate::tr("Кроссфейд слева · Shift+I")
                    } else {
                        crate::tr("Кроссфейд справа · Shift+U")
                    },
                    false,
                    Choice::Fade(*input, 0),
                );
            }
            Popup::Connections(grid) => return grid.render(self, cx),
            Popup::Find(i) => return self.render_finder(cx, f, *i),
            Popup::Picker(picker) => {
                return self.patch_popup(cx, picker, point(px(f.x), px(f.y)), &f.text, &f.plugins);
            }
            Popup::Modes(scope) => {
                let layout = self.views.current;
                let key = if layout.lock_time {
                    "lock"
                } else {
                    layout.ripple.key()
                };
                if *scope {
                    for (title, action) in [
                        (crate::tr("Выбрано"), "ripple"),
                        (crate::tr("Все аудиодорожки"), "ripple_audio"),
                        (crate::tr("Интервью"), "interview"),
                    ] {
                        entry(title, key == action, Choice::EditMode(action));
                    }
                } else {
                    entry(
                        crate::tr("Слайд"),
                        key == "slide",
                        Choice::EditMode("slide"),
                    );
                    entry(
                        crate::tr("Со сдвигом"),
                        layout.ripple != workspace::Ripple::Off,
                        Choice::EditMode("ripple"),
                    );
                    entry(crate::tr("Блок"), key == "lock", Choice::EditMode("lock"));
                }
            }
            Popup::Rows => {
                for (key, label) in PANELS {
                    entry(crate::tr(label), t.visible(key), Choice::Panel(key));
                }
            }
            Popup::Grids => {
                for (g, label) in GRIDS {
                    if !g.musical() || self.state.as_ref().is_some_and(|s| s.music.simple) {
                        entry(crate::tr(label), t.grid == g, Choice::Grid(g));
                    }
                }
                entry(
                    crate::tr("Уместить всю сессию"),
                    t.samples_per_pixel == 0 && self.views.current.zoom == 1,
                    Choice::Fit,
                );
                entry(
                    crate::tr("1 сэмпл на пиксель"),
                    t.samples_per_pixel == 1 && self.views.current.zoom == 1,
                    Choice::Sample,
                );
            }
            Popup::Mini => {
                for (seconds, name) in overview::SPANS.into_iter().zip([
                    crate::tr("30 с"),
                    crate::tr("1 мин"),
                    crate::tr("2 мин"),
                    crate::tr("5 мин"),
                    crate::tr("10 мин"),
                    crate::tr("20 мин"),
                ]) {
                    entry(
                        name,
                        self.views.current.mini_seconds == seconds,
                        Choice::Mini(seconds),
                    );
                }
            }
            Popup::Summary => entry(crate::tr("Показать всю сессию"), false, Choice::Fit),
            Popup::Clock(n) => {
                for (c, label) in CLOCKS {
                    entry(crate::tr(label), t.clocks[*n] == c, Choice::Clock(*n, c));
                }
                entry(
                    crate::tr("Скопировать в буфер"),
                    false,
                    Choice::Copy(f.text.clone()),
                );
                entry(crate::tr("Перейти к сэмплу…"), false, Choice::Locate);
            }
            Popup::Location(m, range) => {
                entry(crate::tr("Перейти к началу"), false, Choice::Seek(m.frame));
                if m.kind == MarkerKind::Section
                    && let Some((a, b)) = self
                        .state
                        .as_ref()
                        .and_then(|s| sections::interval(&s.music, m.frame))
                {
                    entry(
                        crate::tr("Выделить часть аранжировки"),
                        false,
                        Choice::Section(a, b),
                    );
                    entry(
                        crate::tr("Воспроизвести секцию"),
                        false,
                        Choice::Audition(a, b),
                    );
                } else if *range && m.editable {
                    entry(
                        crate::tr("Выделить время"),
                        false,
                        Choice::Section(m.frame, m.end),
                    );
                    entry(
                        crate::tr("Воспроизвести диапазон"),
                        false,
                        Choice::Audition(m.frame, m.end),
                    );
                }
                if *range {
                    entry(crate::tr("Перейти к концу"), false, Choice::Seek(m.end));
                }
                let special = self
                    .state
                    .as_ref()
                    .and_then(|s| cycle::special(&s.music, m));
                if let Some(looping) = special {
                    entry(
                        crate::tr("Воспроизвести диапазон"),
                        false,
                        Choice::Audition(m.frame, m.end),
                    );
                    if looping {
                        entry(
                            crate::tr("Переключить петлю   L"),
                            false,
                            Choice::Time("loop"),
                        );
                    }
                    entry(
                        crate::tr("Выделить регионы"),
                        false,
                        Choice::Time(if looping { "in_loop" } else { "in_punch" }),
                    );
                } else if m.editable {
                    entry(
                        crate::tr("Переименовать…"),
                        false,
                        Choice::Rename(m.clone()),
                    );
                    entry(
                        crate::tr("К курсору воспроизведения"),
                        false,
                        Choice::Move(m.clone()),
                    );
                    entry(crate::tr("Удалить"), false, Choice::Remove(m.id.clone()));
                }
            }
            Popup::Add(frame, family) => {
                use MarkerKind::*;
                if *family == Section
                    && let Some(s) = self.state.as_ref()
                    && let Some((a, b)) = self.edit.selection.timeline
                    && sections::interval(&s.music, a) == Some((a, b))
                    && let Some(m) = s
                        .music
                        .markers
                        .iter()
                        .find(|m| m.kind == Section && m.frame == a && m.editable)
                {
                    let head = self.views.current.edit_at_head;
                    let dest = if head {
                        s.snap.session.transport.sample
                    } else {
                        *frame
                    };
                    let command = |mode, at| {
                        Choice::Arrange(
                            json!({"op":"arrangement.edit","id":m.id,"mode":mode,"at":at}),
                        )
                    };
                    entry(
                        if head {
                            crate::tr("Копия секции к головке")
                        } else {
                            crate::tr("Копия секции сюда")
                        },
                        false,
                        command("copy", dest),
                    );
                    entry(
                        if head {
                            crate::tr("Перенести секцию к головке")
                        } else {
                            crate::tr("Перенести секцию сюда")
                        },
                        false,
                        command("move", dest),
                    );
                    entry(
                        crate::tr("Удалить секцию на всех дорожках"),
                        false,
                        command("delete", 0),
                    );
                    entry(
                        crate::tr("К началу выделенной секции"),
                        false,
                        Choice::Seek(a),
                    );
                    entry(
                        crate::tr("Воспроизвести выделение"),
                        false,
                        Choice::Audition(a, b),
                    );
                }
                let rows = [
                    (Position, crate::tr("Добавить метку…")),
                    (Section, crate::tr("Создать маркер аранжировки")),
                    (Cd, crate::tr("Маркер дорожки CD")),
                    (Cue, crate::tr("Маркер Cue…")),
                    (Range, crate::tr("Добавить диапазон…")),
                ];
                for (kind, label) in rows
                    .iter()
                    .filter(|(k, _)| k == family)
                    .chain(rows.iter().filter(|(k, _)| k != family))
                {
                    entry(label, false, Choice::NewLocation(*frame, *kind, None));
                    if *kind == Section
                        && *family == Section
                        && let Some((a, b)) = self
                            .state
                            .as_ref()
                            .and_then(|s| sections::interval(&s.music, *frame))
                    {
                        entry(
                            crate::tr("Выделить часть аранжировки"),
                            false,
                            Choice::Section(a, b),
                        );
                        entry(
                            crate::tr("Воспроизвести секцию"),
                            false,
                            Choice::Audition(a, b),
                        );
                    }
                }
            }
            Popup::Launcher(frame) => {
                entry(
                    crate::tr("Остановить все сцены"),
                    false,
                    Choice::NewLocation(*frame, MarkerKind::Cue, Some(-1)),
                );
                for (i, label) in sections::CUE_NAMES.iter().enumerate() {
                    entry(
                        label,
                        false,
                        Choice::NewLocation(*frame, MarkerKind::Cue, Some(i as i32)),
                    );
                }
            }
            Popup::Sets(tracks) => return self.sets_menu(cx, tracks, f),
            Popup::SetName(tracks, mode) => {
                input = Some(crate::i18n::message(
                    "{}  ·  дорожек {}",
                    &[
                        format_args!(
                            "{}",
                            if *mode == "copy" {
                                crate::tr("Копия плейлистов")
                            } else {
                                crate::tr("Новый плейлист")
                            }
                        ),
                        format_args!("{}", tracks.len()),
                    ],
                ))
            }
            Popup::Playlists(route) => return self.playlist_popup(cx, route, f),
            Popup::PlaylistName(_, _, mode) => {
                input = Some(
                    match *mode {
                        "rename" => crate::tr("Переименовать плейлист"),
                        "copy" => crate::tr("Имя копии плейлиста"),
                        _ => crate::tr("Имя нового плейлиста"),
                    }
                    .to_owned(),
                )
            }
            Popup::Rename(id) => {
                input = Some(
                    if vca::number(id).is_some() {
                        crate::tr("Название VCA")
                    } else {
                        crate::tr("Название дорожки или шины")
                    }
                    .into(),
                )
            }
            Popup::Name(id, a, b) => {
                input = Some(if id.is_some() {
                    crate::tr("Переименовать").to_string()
                } else if a == b {
                    crate::i18n::message("Метка · {a}", &[format_args!("{a}")])
                } else {
                    crate::i18n::message(
                        "Диапазон · {a} … {b}",
                        &[format_args!("{a}"), format_args!("{b}")],
                    )
                })
            }
            Popup::Locate => input = Some(crate::tr("Позиция в сэмплах").into()),
        }
        let select = matches!(f.menu, Popup::Modes(_));
        let track_menu = matches!(
            f.menu,
            Popup::Track(_)
                | Popup::Height(_)
                | Popup::LayerView(_)
                | Popup::Switch(..)
                | Popup::Fold(..)
        );
        let item_height = if track_menu || matches!(f.menu, Popup::MixMenu(_) | Popup::Launcher(..))
        {
            18.
        } else if select {
            19.
        } else {
            25.
        };
        let width = if matches!(f.menu, Popup::Fold(_, None)) {
            330.
        } else if matches!(f.menu, Popup::Height(_)) {
            116.
        } else if matches!(f.menu, Popup::Switch(..)) {
            153.
        } else if track_menu {
            166.
        } else if matches!(f.menu, Popup::Modes(true)) {
            144.
        } else if select {
            108.
        } else {
            256.
        };
        let y = if select {
            let at = choices
                .iter()
                .position(|(_, on, _)| *on)
                .unwrap_or_default();
            f.y - 4. - at as f32 * item_height
        } else {
            f.y
        };
        let height = if input.is_some() {
            82.
        } else {
            10. + choices.len() as f32 * item_height
        };
        let pos = point(px(f.x), px(f.y));
        let mut popup = stack()
            .absolute()
            .left(px(f.x.min(self.dimensions.0 - width - 2.).max(0.)))
            .top(px(y.min(self.dimensions.1 - height).max(0.)))
            .w(px(width))
            .p_1()
            .bg(dialog_style::raised(0x303031))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|v, _, _, cx| {
                v.floating = None;
                cx.notify();
            }));
        if let Some(title) = input {
            popup = popup
                .child(label(title, MUTED).truncate().h(px(23.)))
                .child(
                    label(format!("{}▏", f.text), INK)
                        .bg(if f.replace {
                            dialog_style::selected(0x395f79)
                        } else {
                            dialog_style::entry(BLACK)
                        })
                        .px_1()
                        .h(px(25.))
                        .text_right()
                        .overflow_hidden(),
                )
                .child(
                    label(crate::tr("Enter   Принять         Esc   Отмена"), MUTED)
                        .text_size(px(11.))
                        .h(px(23.)),
                );
        }
        for (title, tick, action) in choices {
            popup = popup.child(
                row()
                    .flex_none()
                    .h(px(item_height))
                    .when(
                        select || track_menu || matches!(f.menu, Popup::MixMenu(_)),
                        |d| d.text_size(px(11.)),
                    )
                    .cursor_pointer()
                    .hover(|b| b.bg(dialog_style::hover(0x505456)))
                    .px_1()
                    .child(label(if tick { "✓" } else { "" }, GREEN).w(px(17.)))
                    .child(title)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            cx.stop_propagation();
                            v.floating = None;
                            v.choose_timing(&action, pos, tick, cx);
                            cx.notify()
                        }),
                    ),
            );
        }
        if height > self.dimensions.1 {
            return div().absolute().inset_0().child(
                popup
                    .id("timing-scroll")
                    .max_h(px(self.dimensions.1))
                    .overflow_y_scroll(),
            );
        }
        popup
    }
    fn choose_timing(
        &mut self,
        action: &Choice,
        pos: Point<Pixels>,
        tick: bool,
        cx: &mut Context<Self>,
    ) {
        match action {
            Choice::Mix(n, mode) => match *mode {
                1 => self.send(Action::Console(json!({"op":"console.mix_clear","slot":n}))),
                3 => self.recall_mix(*n, true),
                _ => self.mix_name(*n, *mode == 2, pos),
            },
            Choice::Console(cmd) => self.send(Action::Console(cmd.clone())),
            Choice::Track(id, i) => {
                let left = f32::from(pos.x);
                let mut child = pos;
                child.x = px(if left + 332. <= self.dimensions.0 {
                    left + 165.
                } else {
                    (left - 165.).max(0.)
                });
                child.y += px(if *i == 6 { 72. } else { 90. });
                match i {
                    0 => self.rename_route(id, pos),
                    1 | 2 => self.pick(
                        patchbay::Picker::Ports(id.clone(), patchbay::Side::audio(*i == 1), 0),
                        pos,
                    ),
                    3 => self.pick(patchbay::Picker::Plugins(id.clone(), false), pos),
                    4 => self.change(|p| p.devices = true),
                    5 => self.toggle_lane(),
                    6 => self.float_at(Popup::Height(id.clone()), child, String::new()),
                    7 => self.channel_view(id, |l| l.visible = false),
                    8 => self.playlists_at(id, pos),
                    9 => self.float_at(Popup::LayerView(id.clone()), child, String::new()),
                    10 | 11 => self.channel_view(id, |l| l.stacked = *i == 11),
                    12 | 13 => self.open_strip_info(id, pos, *i == 12),
                    16 => self.open_group(id, pos),
                    17 => self.open_duplicate(Some((id, pos))),
                    18 => self.switch_route(id),
                    19 => self.open_remove(Some(id)),
                    26 => self.toggle_freeze(id),
                    14 | 15 => self.shift_tracks(if *i == 14 { "up" } else { "down" }),
                    20..=25 => self.track_height(strip_info::HEIGHTS[*i - 20].1),
                    _ => (),
                }
            }
            Choice::Measure => self.open_measurements(),
            Choice::Spectrum => self.open_compare(),
            Choice::AnalyzeMaster => self.open_export(4),
            Choice::ZoomRange(a, b) => self.zoom_range(*a, *b),
            Choice::Interval(mode) => self.interval(mode),
            Choice::Splice(mode) => self.splice_selection(mode),
            Choice::CopyAudio(cut) => self.copy_audio(*cut),
            Choice::EditMode(mode) => {
                if let Err(err) = self.set_edit_mode(mode) {
                    self.status = err;
                }
            }
            Choice::Bounce(replace, processed) => self.start_bounce(*replace, *processed),
            Choice::Midi(cmd, at) => self.midi_action(*cmd, *at),
            Choice::Audition(a, b) => self.audition_range(*a, *b),
            Choice::Time(
                mode @ ("set_loop" | "set_punch" | "once" | "loop" | "in_loop" | "in_punch"),
            ) => self.transport_action(mode),
            Choice::Time("export") => self.open_export(1),
            Choice::Time("repeat") => self.repeat_audio(1.),
            Choice::Time("copies") => self.repeat_dialog(),
            Choice::Time("fade") => self.range_fade(),
            Choice::Time(mode) => self.time_edit(mode),
            Choice::ClearRange => {
                let _ = self.select_lanes("clear");
            }
            Choice::Fade(input, c) => self.set_edge(*input, *c),
            Choice::Mini(seconds) => self.change(|p| p.mini_seconds = *seconds),
            Choice::Clock(n, c) => self.change(|p| p.timing.clocks[*n] = *c),
            Choice::Grid(g) => self.change(|p| p.timing.grid = *g),
            Choice::Fit => self.zoom(0),
            Choice::Sample => self.change(|p| {
                p.timing.samples_per_pixel = 1;
                p.zoom = 1;
                p.zoom_quarters = 0;
            }),
            Choice::Panel(k) => {
                if let Err(err) =
                    self.workspace("workspace.panel", json!({"panel":k,"enabled":!tick}))
                {
                    self.status = err;
                }
            }
            Choice::Seek(t) => self.send(Action::Seek(*t)),
            Choice::Copy(t) => cx.write_to_clipboard(ClipboardItem::new_string(t.clone())),
            Choice::Locate => self.float_at(Popup::Locate, pos, String::new()),
            Choice::Add(frame, range) => self.begin_add(*frame, *range, pos),
            Choice::Arrange(command) => self.send(Action::Music(command.clone())),
            Choice::NewLocation(at, kind, cue) => self.new_location(*at, *kind, pos, *cue),
            Choice::Section(a, b) => {
                if let Err(err) = self.timeline_span(*a, *b) {
                    self.status = err
                }
            }
            Choice::Rename(m) => self.float_at(
                Popup::Name(Some(m.id.clone()), m.frame, m.end),
                pos,
                m.name.clone(),
            ),
            Choice::Move(m) => {
                if let Some(s) = &self.state {
                    let a = s.snap.session.transport.sample;
                    self.send(Action::Music(
                        json!({"op":"location.move","id":m.id,"start":a,"end":a+(m.end-m.frame)}),
                    ));
                }
            }
            Choice::Remove(id) => self.send(Action::Music(json!({"op":"location.remove","id":id}))),
        }
    }
}
enum Choice {
    Midi(midi_region::Command, i64),
    Audition(i64, i64),
    Bounce(bool, bool),
    EditMode(&'static str),
    Time(&'static str),
    Console(Value),
    Mix(u8, u8),
    Track(String, usize),
    Measure,
    Spectrum,
    AnalyzeMaster,
    ZoomRange(i64, i64),
    ClearRange,
    Interval(&'static str),
    CopyAudio(bool),
    Splice(&'static str),
    Fade(bool, usize),
    Clock(usize, Clock),
    Mini(u32),
    Grid(Grid),
    Panel(&'static str),
    Fit,
    Sample,
    Seek(i64),
    Copy(String),
    Locate,
    Add(i64, bool),
    NewLocation(i64, MarkerKind, Option<i32>),
    Arrange(Value),
    Section(i64, i64),
    Rename(Marker),
    Move(Marker),
    Remove(String),
}

fn tick_label(x: f32, text: String, top: f32) -> Div {
    label(text, 0x909090)
        .absolute()
        .top(px(top))
        .left(px(x + 1.))
        .h(px(15.))
        .line_height(px(14.))
        .text_size(px(10.))
        .whitespace_nowrap()
}
fn flag(x: f32, text: String, reverse: bool, color: u32) -> Div {
    let mut tag = div()
        .absolute()
        .top_0()
        .h(px(16.))
        .flex()
        .cursor_pointer()
        .when(reverse, |b| b.flex_row_reverse())
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, w, _| {
                    let mut path = PathBuilder::fill();
                    let x = if reverse {
                        b.origin.x + b.size.width
                    } else {
                        b.origin.x
                    };
                    let dx = if reverse { -4. } else { 4. };
                    let y = b.origin.y;
                    path.move_to(point(x, y));
                    path.line_to(point(x + px(dx), y));
                    path.line_to(point(x + px(dx), y + px(14.)));
                    path.line_to(point(x, y + px(16.)));
                    path.close();
                    if let Ok(p) = path.build() {
                        w.paint_path(p, rgb(color));
                    }
                },
            )
            .w(px(4.))
            .h(px(16.)),
        )
        .child(
            label(
                text,
                if matches!(color, 0x49b958 | 0xd6ac38 | 0xb27ac4 | 0x608db4 | 0x577da2) {
                    BLACK
                } else {
                    INK
                },
            )
            .h(px(14.))
            .line_height(px(14.))
            .px_1()
            .text_size(px(10.))
            .bg(rgb(color))
            .max_w(px(185.))
            .truncate(),
        );
    if reverse {
        tag = tag.right(px(x.max(0.)));
    } else {
        tag = tag.left(px(x));
    }
    tag
}
type GridLines = Vec<(f32, u32)>;
impl Live {
    fn selection_tips(&self, mut row: Div, s: &State, scale: Scale, cx: &Context<Self>) -> Div {
        if self.views.current.hide_tips {
            return row;
        }
        let Some((a, b)) = self.preview_extent().or_else(|| self.edit_extent(s)) else {
            return row;
        };
        let w = ((scale.x(b) - scale.x(a)) * 0.5).clamp(0.5, 12.5);
        for (start, t) in [(true, a), (false, b)] {
            let at = (scale.x(t) * self.factor).round() / self.factor;
            if at < 0. || at > scale.width {
                continue;
            }
            let x = if start { at } else { at - w };
            row = row.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top_0()
                    .w(px(w))
                    .h(px(12.5))
                    .cursor_col_resize()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let mut p = PathBuilder::fill();
                                p.move_to(bounds.origin);
                                p.line_to(bounds.top_right());
                                p.line_to(if start {
                                    bounds.bottom_left()
                                } else {
                                    bounds.bottom_right()
                                });
                                p.close();
                                if let Ok(path) = p.build() {
                                    window.paint_path(path, rgb(0xe80000))
                                }
                            },
                        )
                        .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.ruler_span((a, b), start, scale, e);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.float_at(Popup::Rows, e.position, String::new());
                            cx.notify();
                        }),
                    ),
            );
        }
        row
    }
    pub(super) fn rulers(&self, cx: &Context<Self>, s: &State, scale: Scale) -> (Div, GridLines) {
        let t = self.views.current.timing;
        let session = &s.snap.session;
        let end = session.end.max(0);
        let here = self.visible_head(session.transport.sample);
        let axis = Axis::new(&s.music, session.rate);
        let kind = t.grid_for(axis);
        let step = self.anchors.grid(kind, axis);
        let modern = self.cinema();
        let c = self.colors();
        let needle = if modern { c.needle } else { 0xe00000 };
        let grid: Vec<_> = step
            .ticks(scale)
            .into_iter()
            .map(|(i, f)| {
                let period = match kind {
                    Grid::Bar => 1,
                    Grid::Quarter => axis.meter,
                    Grid::Eighth => 2 * axis.meter,
                    Grid::Sixteenth => 4 * axis.meter,
                    Grid::Thirtysecond => 8 * axis.meter,
                    Grid::Triplet => 3 * axis.meter,
                    Grid::Frame => axis.fps.round() as i64,
                    _ => 10,
                };
                (
                    scale.x(f),
                    if modern {
                        tint(c.edge, c.base, if i % period == 0 { 80 } else { 35 })
                    } else if f == 0 {
                        0x3045de
                    } else if i % period == 0 {
                        0xc2c2c2
                    } else if i % 2 == 0 {
                        0x858585
                    } else {
                        0x595959
                    },
                )
            })
            .collect();
        let tick_label =
            |x, text, top| tick_label(x, text, top).when(modern, |b| b.text_color(rgb(c.sub)));
        let mut header = stack()
            .flex_none()
            .bg(rgb(if modern { c.panel } else { BAR }));
        for (count, (key, name)) in PANELS[..7]
            .iter()
            .chain(&PANELS[10..])
            .copied()
            .filter(|(k, _)| t.visible(k))
            .enumerate()
        {
            let (key, name) =
                if key == "minutes" && !t.samples && scale.span < i64::from(session.rate) / 4 {
                    ("samples", crate::tr("Сэмплы"))
                } else {
                    (key, name)
                };
            let range = key == "ranges";
            let family = sections::family(key);
            let markers = family.is_some();
            let mut title = pack()
                .w(px(SIDE))
                .h_full()
                .flex_none()
                .pr(px(4.))
                .child(
                    label(crate::tr(name), if modern { c.sub } else { 0xcacaca })
                        .text_right()
                        .flex_1()
                        .text_size(px(10.5))
                        .truncate(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        v.float_at(Popup::Rows, e.position, String::new());
                        cx.notify();
                    }),
                );
            if let Some(family) = family {
                for (i, symbol) in ["<", "+ ", ">"].iter().copied().enumerate() {
                    title = title.child(
                        label(symbol, if modern { c.text } else { INK })
                            .text_size(px(10.))
                            .w(px(13.))
                            .text_center()
                            .cursor_pointer()
                            .hover(|b| b.bg(rgb(0x686868)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                    if i == 1 {
                                        v.new_location(here, family, e.position, None);
                                    } else {
                                        v.hop_type(range, i == 2, Some(family));
                                    }
                                    cx.notify();
                                }),
                            ),
                    );
                }
            }
            let frame = move |v: &Live, e: &MouseDownEvent| {
                let raw = scale.time(e.position.x);
                (if t.snap && !e.modifiers.alt {
                    v.anchors.grid(kind, axis).snap(raw, scale)
                } else {
                    raw
                })
                .clamp(0, end)
            };
            let mut row = div()
                .flex_1()
                .h_full()
                .relative()
                .overflow_hidden()
                .bg(rgb(if modern {
                    if markers { c.base } else { c.panel }
                } else if markers {
                    0x474747
                } else {
                    BLACK
                }))
                .border_b_1()
                .border_color(rgb(if modern {
                    c.dark
                } else if markers {
                    0x1b1b1b
                } else {
                    0x818181
                }))
                .cursor_crosshair()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        if range && e.click_count == 2 {
                            if let Some(s) = v.state.as_ref() {
                                v.gesture = Some(Gesture::Flag(Box::new(FlagDrag::new(
                                    scale,
                                    s,
                                    e,
                                    frame(v, e),
                                    None,
                                    t,
                                    &v.anchors,
                                ))));
                            }
                        } else if let Some(family) = family
                            && e.click_count == 2
                        {
                            v.new_location(frame(v, e), family, e.position, None);
                        } else {
                            v.begin_scrub(scale, e);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                        v.float_at(
                            if let Some(family) = family {
                                Popup::Add(frame(v, e), family)
                            } else {
                                Popup::Rows
                            },
                            e.position,
                            String::new(),
                        );
                        cx.notify();
                    }),
                );
            let hair = px(1. / self.factor);
            if markers {
                for &(x, color) in &grid {
                    row = row.child(line(x, color).w(hair));
                }
                if range {
                    let end = match &self.gesture {
                        Some(Gesture::Flag(d)) if d.session_end => d.bounds.1,
                        _ => end,
                    };
                    for (at, label, rev) in [
                        (s.music.origin, crate::tr("Начало"), false),
                        (end, crate::tr("Конец"), true),
                    ] {
                        let x = scale.x(at);
                        if x >= 0. && x <= scale.width {
                            row = row.child(
                                flag(
                                    if rev { scale.width - x } else { x },
                                    label.to_owned(),
                                    rev,
                                    0x49b958,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if rev
                                            && let Some(s) = &v.state
                                            && s.snap.session.transport.stopped
                                        {
                                            let mut d =
                                                FlagDrag::new(scale, s, e, at, None, t, &v.anchors);
                                            d.session_end = true;
                                            v.gesture = Some(Gesture::Flag(Box::new(d)));
                                        } else {
                                            v.send(Action::Seek(at));
                                        }
                                        cx.notify();
                                    }),
                                ),
                            );
                        }
                    }
                }
                if range
                    && let Some(Gesture::Flag(d)) = &self.gesture
                    && d.moving
                    && !d.session_end
                    && d.source.is_none()
                {
                    let (a, b) = d.bounds;
                    row = row.child(
                        div()
                            .absolute()
                            .h_full()
                            .left(px(scale.x(a)))
                            .w(px((scale.x(b) - scale.x(a)).max(1.)))
                            .bg(rgba(0x64bf6588))
                            .border_x_1()
                            .border_color(rgb(GREEN)),
                    );
                }
                let mut bands = std::collections::BTreeMap::new();
                if family == Some(MarkerKind::Section) {
                    row = self.section_bands(&s.music, row, scale, &mut bands);
                }
                let marks = if range {
                    &s.music.ranges
                } else {
                    &s.music.markers
                };
                let special = [s.music.cycle.as_ref(), s.music.punch_range.as_ref()];
                for mark in marks
                    .iter()
                    .filter(|m| range || Some(m.kind) == family)
                    .chain(special.into_iter().flatten().filter(|_| range))
                    .filter(|m| m.end >= scale.start && m.frame <= scale.start + scale.span)
                    .take(1000)
                {
                    let purpose = cycle::special(&s.music, mark);
                    let color = match purpose {
                        Some(true) => 0x2e41e6,
                        Some(false) => 0x7c3a3a,
                        None => match mark.kind {
                            MarkerKind::Section => bands
                                .get(&self.marker_bounds(mark).0)
                                .copied()
                                .unwrap_or(0xd6ac38),
                            MarkerKind::Cd => 0x5e88d0,
                            MarkerKind::Cue => 0xb27ac4,
                            _ => 0x49b958,
                        },
                    };
                    let (start, stop) = self.marker_bounds(mark);
                    let x = scale.x(start);
                    let end_x = scale.x(stop);
                    if range && purpose.is_none() {
                        row = row.child(
                            div()
                                .absolute()
                                .top(px(13.))
                                .left(px(x.max(0.)))
                                .w(px((end_x.min(scale.width) - x.max(0.)).max(0.)))
                                .h(px(2.))
                                .bg(rgb(color)),
                        );
                    }
                    for rev in [false, true] {
                        if rev && !range {
                            continue;
                        }
                        let at = if rev { stop } else { start };
                        let x = scale.x(at);
                        if x < 0. || x > scale.width {
                            continue;
                        }
                        let m = mark.clone();
                        let source = m.clone();
                        let name = if rev && purpose.is_none() {
                            String::new()
                        } else {
                            m.name.clone()
                        };
                        row = row.child(
                            flag(if rev { scale.width - x } else { x }, name, rev, color)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if source.editable
                                            && let Some(s) = v.state.as_ref()
                                        {
                                            v.gesture =
                                                Some(Gesture::Flag(Box::new(FlagDrag::new(
                                                    scale,
                                                    s,
                                                    e,
                                                    at,
                                                    Some((source.clone(), rev)),
                                                    t,
                                                    &v.anchors,
                                                ))));
                                        } else {
                                            v.send(Action::Seek(at));
                                        }
                                        cx.notify();
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        v.float_at(
                                            Popup::Location(m.clone(), range),
                                            e.position,
                                            String::new(),
                                        );
                                        cx.notify();
                                    }),
                                ),
                        );
                    }
                }
            } else if key == "tempo" {
                let mut last = -95.;
                for tempo in s
                    .music
                    .tempos
                    .iter()
                    .skip(
                        s.music
                            .tempos
                            .partition_point(|p| p.frame <= scale.start)
                            .saturating_sub(1),
                    )
                    .take_while(|q| q.frame <= scale.start + scale.span)
                {
                    let x = scale.x(tempo.frame).max(0.);
                    if x >= last + 95. {
                        row = row.child(tick_label(
                            x,
                            format!(
                                "♩ {:.2} {}{}",
                                tempo.bpm,
                                if tempo.ramp { "↗ " } else { "" },
                                if axis.simple {
                                    format!(" {}/{}", axis.meter, axis.denom)
                                } else {
                                    String::new()
                                }
                            ),
                            1.,
                        ));
                        last = x;
                    }
                }
            } else if key == "beats" && !axis.simple {
                row = row.child(tick_label(
                    1.,
                    crate::tr("Переменный темп или размер · используйте часы Такты:Доли")
                        .to_string(),
                    1.,
                ));
            } else {
                let ticks = match key {
                    "timecode" => axis.step(Grid::Frame),
                    "beats" => axis.step(Grid::Bar),
                    "samples" => Step::new(1.),
                    _ => Step::new(axis.rate as f64 / 1000.),
                };
                let unit = scale.span as f64 / f64::from(scale.width);
                let distance = match key {
                    "minutes" => 215.,
                    "timecode" => 86.,
                    "beats" => 60.,
                    _ => 96.,
                };
                let ticks = if key == "timecode"
                    && unit * distance >= ticks.period * axis.fps.round() * 0.5
                {
                    Step {
                        period: ticks.period * axis.fps.round(),
                        offset: ticks.offset,
                    }
                } else {
                    ticks
                };
                let minor = if key == "minutes" && unit * distance >= axis.rate as f64 {
                    Step::new(axis.rate as f64)
                } else {
                    ticks
                };
                for (_, at) in minor.ticks(scale, 10.) {
                    row = row.child(line(scale.x(at), 0x6a6a6a).w(hair).top(px(13.)));
                }
                for (_, at) in ticks.ticks(scale, distance) {
                    if at < 0 {
                        continue;
                    }
                    let x = scale.x(at);
                    let text = match key {
                        "timecode" => axis.timecode(at),
                        "samples" => at.to_string(),
                        "beats" => format!("{}|1", ticks.index(at).round() as i64 + 1),
                        _ if unit * distance < axis.rate as f64 => clock(at as u64, session.rate),
                        _ => {
                            let sec = at / axis.rate;
                            format!("{:02}:{:02}:{:02}", sec / 3600, sec / 60 % 60, sec % 60)
                        }
                    };
                    row = row
                        .child(line(x, 0x888888).top(px(11.)).w(hair))
                        .child(tick_label(x, text, 1.));
                }
            }
            let at = (scale.x(self.visible_head(self.display_sample)) * self.factor).round()
                / self.factor;
            row = row.child(line(at, needle).w(hair));
            if count == 0 {
                row = row.child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            let mut p = PathBuilder::fill();
                            p.move_to(b.origin);
                            p.line_to(b.origin + point(px(10.), px(0.)));
                            p.line_to(b.origin + point(px(5.), px(5.)));
                            p.close();
                            if let Ok(path) = p.build() {
                                w.paint_path(path, rgb(needle));
                            }
                        },
                    )
                    .absolute()
                    .left(px(at - 5.))
                    .top_0()
                    .w(px(10.))
                    .h(px(5.)),
                );
                row = self.selection_tips(row, s, scale, cx);
            }
            header = header.child(
                pack()
                    .gap_0()
                    .h(px(17.))
                    .flex_none()
                    .child(title)
                    .child(row),
            );
        }
        (header, grid)
    }
}

// Preserve the point under the pointer when the user grabs a label,
// but snap the actual edge. Only release commits to libardour.
pub(super) struct FlagDrag {
    session_end: bool,
    double: bool,
    scale: Scale,
    revision: u64,
    origin: Pixels,
    moving: bool,
    magnet: Option<Magnet>,
    frame: i64,
    source: Option<(Marker, bool)>,
    bounds: (i64, i64),
}
impl FlagDrag {
    fn new(
        scale: Scale,
        s: &State,
        e: &MouseDownEvent,
        frame: i64,
        source: Option<(Marker, bool)>,
        t: Timing,
        anchors: &Anchors,
    ) -> Self {
        Self {
            scale,
            revision: s.snap.version.revision,
            session_end: false,
            origin: e.position.x,
            double: e.click_count == 2,
            moving: false,
            magnet: t.magnet(s, e.modifiers.alt, anchors),
            frame,
            source,
            bounds: (frame, frame),
        }
    }
    fn update(&mut self, at: Pixels, end: i64) {
        if f32::from(self.origin - at).abs() >= 3. {
            self.moving = true;
        }
        if !self.moving {
            return;
        }
        let delta = self.scale.time(at) - self.scale.time(self.origin);
        let raw = if self.session_end || self.source.is_some() {
            self.frame + delta
        } else {
            self.scale.time(at)
        };
        let next = self
            .magnet
            .as_ref()
            .map_or(raw, |step| step.snap(raw, self.scale))
            .clamp(0, if self.session_end { 1 << 48 } else { end });
        self.bounds = match &self.source {
            _ if self.session_end => (next, next),
            Some((m, _)) if m.frame == m.end => (next, next),
            Some((m, true)) => (m.frame, next.max(m.frame + 1)),
            Some((m, false)) => (next.min(m.end - 1), m.end),
            None => (self.frame.min(next), self.frame.max(next)),
        };
    }
}
impl Live {
    pub(super) fn marker_bounds(&self, mark: &Marker) -> (i64, i64) {
        if let Some(Gesture::Flag(d)) = &self.gesture
            && d.moving
            && d.source.as_ref().is_some_and(|(m, _)| m.id == mark.id)
        {
            return d.bounds;
        }
        (mark.frame, mark.end)
    }
    pub(super) fn flag_drag(&mut self, d: &mut FlagDrag, pos: Point<Pixels>, finish: bool) {
        let Some(s) = self.state.as_ref() else { return };
        if s.snap.version.revision != d.revision || s.snap.session.transport.rolling {
            return;
        }
        d.update(pos.x, s.snap.session.end.max(0));
        if !finish {
            return;
        }
        let (a, b) = d.bounds;
        if d.session_end {
            self.send(if d.moving {
                Action::Music(json!({"op":"session.set_end","frame":b}))
            } else if d.double {
                Action::Music(json!({"op":"session.fit_end"}))
            } else {
                Action::Seek(d.frame)
            });
        } else if let Some((m, _)) = &d.source {
            if !d.moving {
                if d.double
                    && m.kind == MarkerKind::Section
                    && let Some((a, b)) = sections::interval(&s.music, m.frame)
                {
                    if let Err(err) = self.timeline_span(a, b) {
                        self.status = err
                    }
                    return;
                }
                self.send(Action::Seek(d.frame));
            } else if m.editable && (a, b) != (m.frame, m.end) {
                if let Some(cycle) = cycle::special(&s.music, m) {
                    return self.set_transport_range(cycle, a, b);
                }
                self.send(Action::Music(
                    json!({"op":"location.move","id":m.id,"start":a,"end":b}),
                ));
            }
        } else if !d.moving {
            if d.double {
                self.begin_add(d.frame, true, pos);
            }
        } else if a < b {
            let title = crate::i18n::message(
                "Диапазон {}",
                &[format_args!("{}", s.music.ranges.len() + 1)],
            );
            self.float_at(Popup::Name(None, a, b), pos, title);
        }
    }
}

// Sorted boundaries stay out of the paint loop. Capture a cheap immutable
// reference at mouse-down so another controller cannot move a snap target.
#[derive(Default)]
pub(super) struct Anchors {
    edges: Arc<[i64]>,
    marks: Arc<[i64]>,
}
impl Anchors {
    pub fn refresh(&mut self, old: Option<&State>, s: &State) {
        let sorted = |mut v: Vec<i64>| {
            v.sort_unstable();
            v.dedup();
            Arc::from(v)
        };
        if old.is_none_or(|o| !Arc::ptr_eq(&o.regions, &s.regions)) {
            self.edges = sorted(
                s.regions
                    .iter()
                    .flat_map(|r| [r.start, r.start + r.length])
                    .collect(),
            );
        }
        let m = &s.music;
        if old.is_none_or(|o| {
            !Arc::ptr_eq(&o.music, m)
                && (o.music.markers != m.markers
                    || o.music.ranges != m.ranges
                    || o.music.cycle != m.cycle
                    || o.music.punch_range != m.punch_range)
        }) {
            self.marks = sorted(
                m.markers
                    .iter()
                    .chain(&m.ranges)
                    .chain(&m.cycle)
                    .chain(&m.punch_range)
                    .flat_map(|l| [l.frame, l.end])
                    .collect(),
            );
        }
    }
    fn grid(&self, g: Grid, a: Axis) -> Magnet {
        match g {
            Grid::Edges => Magnet::Points(self.edges.clone()),
            Grid::Marks => Magnet::Points(self.marks.clone()),
            _ => Magnet::Regular(a.step(g)),
        }
    }
}
pub(super) enum Magnet {
    Regular(Step),
    Points(Arc<[i64]>),
}
impl Magnet {
    pub fn snap(&self, at: i64, scale: Scale) -> i64 {
        match self {
            Self::Regular(s) => s.snap(at, scale),
            Self::Points(points) => {
                let i = points.partition_point(|p| *p < at);
                points[i.saturating_sub(1)..(i + 1).min(points.len())]
                    .iter()
                    .copied()
                    .min_by_key(|x| x.abs_diff(at))
                    .filter(|&x| (scale.x(x) - scale.x(at)).abs() <= 10.)
                    .unwrap_or(at)
            }
        }
    }
    fn adjacent(&self, at: i64, next: bool) -> i64 {
        match self {
            Self::Regular(s) => s.adjacent(at, next),
            Self::Points(p) => if next {
                p.get(p.partition_point(|v| *v <= at))
            } else {
                p.partition_point(|v| *v < at).checked_sub(1).map(|i| &p[i])
            }
            .copied()
            .unwrap_or(at),
        }
    }
    fn ticks(&self, scale: Scale) -> Vec<(i64, i64)> {
        match self {
            Self::Regular(s) => s.ticks(scale, 7.).collect(),
            Self::Points(p) => {
                let start = p.partition_point(|v| *v < scale.start);
                let mut last = -10.;
                p[start..]
                    .iter()
                    .copied()
                    .take_while(|v| *v <= scale.start + scale.span)
                    .filter(|v| {
                        let x = scale.x(*v);
                        if x - last >= 3. {
                            last = x;
                            true
                        } else {
                            false
                        }
                    })
                    .take(2048)
                    .map(|x| (0, x))
                    .collect()
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Axis, FlagDrag, Grid, Layout, Marker, PANELS, Scale, Step, Timing, px};
    fn axis() -> Axis {
        Axis {
            rate: 48000,
            tc_rate: 48000,
            fps: 30000. / 1001.,
            drop: true,
            offset: 0,
            beat: 48000. * 60. / 137.,
            meter: 7,
            denom: 8,
            simple: true,
        }
    }
    fn scale() -> Scale {
        Scale {
            left: 314.,
            width: 1606.,
            start: 0,
            dpi: 2.,
            span: 770880,
        }
    }
    #[test]
    fn mini_bar_alignment_uses_meter_and_fractional_period() {
        let a = axis();
        assert_eq!(a.nearest_bar(0), (0, 1));
        assert_eq!(a.nearest_bar(48000), ((3.5 * a.beat).round() as i64, 2));
        let late = (12345. * 3.5 * a.beat).round() as i64;
        assert_eq!(a.nearest_bar(late - 1), (late, 12346));
    }
    #[test]
    fn smpte_ten_minutes_and_negative_origin() {
        let a = axis();
        let tc = a.step(Grid::Frame);
        for (frame, label) in [
            (0, "00:00:00;00"),
            (1799, "00:00:59;29"),
            (1800, "00:01:00;02"),
            (17982, "00:10:00;00"),
            (107892, "01:00:00;00"),
        ] {
            assert_eq!(a.timecode(tc.at(frame)), label);
        }
        let a = Axis {
            fps: 25.,
            drop: false,
            offset: -48000,
            ..a
        };
        assert_eq!(a.timecode(0), "−00:00:01:00");
        assert_eq!(a.timecode(48000), "00:00:00:00");
        assert_eq!(a.step(Grid::Frame).adjacent(48000, true), 49920);
    }
    #[test]
    fn no_cumulative_rounding_and_magnet_in_screen_units() {
        let a = axis();
        assert_eq!(a.step(Grid::Bar).at(137), 48000 * 60 * 7 / 2);
        let step = a.step(Grid::Triplet);
        assert_eq!(step.at(137 * 3 * 90), 48000 * 60 * 90);
        for n in [0, 1, 5, 50, 1234567] {
            assert_eq!(step.adjacent(step.at(n), true), step.at(n + 1));
            assert_eq!(step.adjacent(step.at(n), false), step.at(n - 1));
        }
        let beat = Step::new(24000.);
        assert_eq!(beat.snap(124800, scale()), 120000);
        assert_eq!(beat.snap(124801, scale()), 124801);
        assert_eq!(
            beat.snap(
                124800,
                Scale {
                    span: 5000,
                    ..scale()
                }
            ),
            124800
        );
    }
    #[test]
    fn edge_drag_keeps_handle_offset_and_prevents_reversal() {
        let mut d = FlagDrag {
            session_end: false,
            double: false,
            scale: scale(),
            revision: 0,
            origin: px(600.),
            moving: false,
            magnet: Some(super::Magnet::Regular(Step::new(24000.))),
            frame: 110400,
            source: Some((
                Marker {
                    midi_scene: None,
                    cd_info: None,
                    bbt: None,
                    end_bbt: None,
                    hidden: false,
                    configurable: true,
                    locked: false,
                    id: "5".into(),
                    kind: super::MarkerKind::Range,
                    cue: None,
                    frame: 110400,
                    end: 141000,
                    name: "A".into(),
                    editable: true,
                },
                false,
            )),
            bounds: (110400, 110400),
        };
        d.update(px(618.), 768000);
        assert_eq!(d.bounds, (120000, 141000));
        d.update(px(710.), 768000);
        assert_eq!(d.bounds, (140999, 141000));
    }
    #[test]
    fn sparse_targets_choose_nearest_and_never_repeat_current() {
        let m = super::Magnet::Points([2400, 4800, 132000].into());
        assert_eq!(m.snap(1300, scale()), 2400);
        assert_eq!(m.snap(3700, scale()), 4800);
        assert_eq!(m.snap(90000, scale()), 90000);
        assert_eq!(m.adjacent(4800, false), 2400);
        assert_eq!(m.adjacent(4800, true), 132000);
        assert_eq!(m.adjacent(132000, true), 132000);
        let empty = super::Magnet::Points([].into());
        assert_eq!(empty.snap(80, scale()), 80);
    }
    #[test]
    fn old_profiles_load_and_blank_rulers_are_rejected() {
        let mut old = serde_json::to_value(Layout::default()).unwrap();
        old.as_object_mut().unwrap().remove("timing");
        assert_eq!(
            Layout::decode(&serde_json::to_vec(&old).unwrap())
                .unwrap()
                .timing,
            Timing::default()
        );
        let mut t = Timing::default();
        for (panel, _) in PANELS {
            t.set(panel, false);
        }
        assert!(!t.valid());
    }
}
