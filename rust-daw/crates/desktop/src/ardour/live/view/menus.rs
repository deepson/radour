// SPDX-License-Identifier: GPL-3.0-or-later
//! Header and canvas menus share actions. The context anchor and its audio
//! sample stay fixed, even when navigating into a child on the other side.
use super::*;
use std::{cell::RefCell, rc::Rc};

pub(super) const BAR_ORDER: [usize; 8] = [0, 1, 2, 7, 3, 4, 5, 6];

#[derive(Default)]
pub(super) struct Navigation {
    pub bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    pub context: bool,
    pub empty_lane: bool,
    pub port: Option<port_pass::Target>,
    pub cue: Option<(Arc<[usize]>, usize)>,
    pub path: Vec<Option<usize>>,
    last: Option<Point<Pixels>>,
    hover: Option<(usize, usize)>,
}
impl Navigation {
    pub fn begin(&mut self, context: bool, mouse: Point<Pixels>) {
        self.context = context;
        self.empty_lane = false;
        self.cue = None;
        self.port = None;
        self.last = Some(mouse);
        self.hover = None;
        self.path = vec![None]
    }
    // GPUI can redispatch a stationary pointer on redraw. It must not
    // override keyboard focus or open the first submenu on a context click.
    pub fn moved(&mut self, at: Point<Pixels>) -> bool {
        self.last.replace(at) != Some(at)
    }
    fn focus(&mut self, depth: usize, row: usize, child: bool) {
        self.path.truncate(depth);
        self.path.push(Some(row));
        if child {
            self.path.push(None)
        }
        self.hover = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PageId {
    Header(usize),
    Context,
    EmptyLane,
    Frozen,
    Body,
    Edit,
    Playback,
    Select,
    Level,
    Fades,
    Copies,
    Trim,
    Nudge,
    Layers,
    Position,
    Targets,
    Joining,
    Analysis,
    ControlRoom,
    Point,
    Magnet,
    Timing,
    Heights,
    Primary,
    Secondary,
    Scales,
    Magnification,
    Anchor,
    Panning,
    WaveSettings,
    LayerView,
    Automation,
    Extras,
}
#[derive(Clone, Copy)]
enum Item {
    Action(usize, usize),
    Sub(&'static str, PageId),
}
impl Item {
    fn child(self) -> Option<PageId> {
        if let Self::Sub(_, p) = self {
            Some(p)
        } else {
            None
        }
    }
}
impl PageId {
    fn rows(self) -> Vec<Item> {
        use Item::{Action as A, Sub as S};
        use PageId::*;
        let region = |indexes: &[usize]| indexes.iter().map(|j| A(7, *j)).collect();
        match self {
            Header(cinema::MAIN) => vec![
                A(0, 0),
                A(0, 8),
                A(0, 4),
                S(crate::tr("Сессия"), Header(0)),
                S(crate::tr("Транспорт"), Header(1)),
                S(crate::tr("Правка"), Header(2)),
                S(crate::tr("Область"), Header(7)),
                S(crate::tr("Дорожка"), Header(3)),
                S(crate::tr("Вид"), Header(4)),
                S(crate::tr("Окна"), Header(5)),
                A(2, 13),
                S(crate::tr("Справка"), Header(6)),
            ],
            Header(0) => vec![
                A(0, 9),
                A(0, 10),
                A(0, 11),
                A(0, 2),
                A(0, 0),
                A(0, 6),
                A(0, 7),
                A(0, 1),
                A(3, 5),
                A(0, 8),
                A(0, 12),
                A(0, 3),
                A(0, 4),
                A(0, 5),
                A(0, 13),
                A(0, 19),
                A(0, 20),
                A(0, 21),
                A(0, 14),
                S(crate::tr("Секция мониторинга"), ControlRoom),
            ],
            Header(19) => vec![
                A(19, 0),
                A(19, 1),
                A(19, 2),
                S(crate::tr("После реплики"), Header(20)),
                A(19, 3),
                A(19, 4),
                A(19, 5),
                A(19, 6),
                A(1, 28),
                A(1, 29),
                A(1, 4),
                A(19, 8),
                A(19, 7),
            ],
            Header(1) => (0..28)
                .map(|n| {
                    if n == 4 {
                        S(crate::tr("Реплики"), Header(19))
                    } else {
                        A(1, n)
                    }
                })
                .chain([
                    A(1, 30),
                    S(crate::tr("Запись и предпуск"), Header(18)),
                    S(crate::tr("Скорость воспроизведения"), Header(15)),
                    S(crate::tr("Автоматизация фейдера"), Header(16)),
                ])
                .collect(),
            Header(22) => [8, 12, 13, 11, 10, 7, 6, 14, 15, 9]
                .into_iter()
                .map(|j| A(22, j))
                .collect(),
            Header(21) => (0..24).map(|k| A(21, k)).collect(),
            Header(4) => vec![
                A(4, 14),
                S(crate::tr("Слои областей"), LayerView),
                S(crate::tr("Автоматизация"), Automation),
                S(crate::tr("Основной счётчик"), Primary),
                S(crate::tr("Дополнительный счётчик"), Secondary),
                S(crate::tr("Линейки"), Scales),
                S(crate::tr("Масштаб"), Magnification),
                S(crate::tr("Фокус при масштабировании"), Anchor),
                S(crate::tr("Прокрутка"), Panning),
                S(crate::tr("Форма волны"), WaveSettings),
                A(4, 2),
                S(crate::tr("Виды редактора"), Header(21)),
                A(3, 3),
                A(3, 4),
                A(4, 36),
                A(4, 37),
                A(4, 3),
                S(crate::tr("Панели и режимы"), Extras),
                A(4, 6),
                A(4, 7),
                A(4, 5),
            ],
            Primary | Secondary => (0..rulers::CLOCKS.len())
                .map(|i| A(if self == Primary { 11 } else { 12 }, i))
                .chain([A(4, 35)])
                .collect(),
            Scales => (0..rulers::PANELS.len()).map(|i| A(13, i)).collect(),
            Magnification => vec![
                A(4, 15),
                A(4, 16),
                A(4, 17),
                A(4, 18),
                A(3, 18),
                A(4, 19),
                A(3, 0),
                A(3, 1),
            ],
            Anchor => (0..navigation::FOCUS.len())
                .map(|i| A(14, i))
                .chain([A(4, 20)])
                .collect(),
            Panning => vec![A(4, 21), A(4, 22), A(4, 23), A(4, 24), A(4, 0), A(4, 1)],
            LayerView => vec![A(4, 25), A(4, 26)],
            Automation => vec![A(4, 27), A(4, 28), A(4, 29), A(2, 20)],
            WaveSettings => [30, 31, 9, 10, 11, 32, 33, 34]
                .into_iter()
                .map(|j| A(4, j))
                .collect(),
            Extras => [4, 12, 13, 8].into_iter().map(|j| A(4, j)).collect(),
            Header(3) => vec![
                A(3, 5),
                A(3, 11),
                A(3, 12),
                A(3, 13),
                A(3, 14),
                A(3, 6),
                A(3, 7),
                A(3, 8),
                A(3, 15),
                A(3, 16),
                S(crate::tr("Высота"), Heights),
                A(3, 17),
                A(3, 2),
                A(3, 3),
                A(3, 4),
                A(3, 9),
                A(3, 19),
                A(3, 20),
                A(3, 21),
                A(3, 22),
            ],
            Heights => vec![
                A(3, 18),
                A(10, 0),
                A(10, 1),
                A(10, 2),
                A(10, 3),
                A(10, 4),
                A(3, 0),
                A(3, 1),
                A(3, 10),
            ],
            Header(2) => vec![
                A(2, 0),
                A(2, 1),
                A(2, 5),
                A(2, 6),
                A(2, 3),
                A(2, 2),
                A(2, 4),
                S(crate::tr("Выделить"), Targets),
                A(2, 14),
                A(2, 15),
                S(crate::tr("Обрезать"), Trim),
                S(crate::tr("Объединить"), Joining),
                S(crate::tr("Фейд"), Fades),
                S(crate::tr("Проанализировать"), Analysis),
                S(crate::tr("Изменить время"), Timing),
                S(crate::tr("Точка правки"), Point),
                A(2, 18),
                S(crate::tr("Прилипание и сетка"), Magnet),
                A(2, 19),
                A(2, 20),
                A(2, 13),
            ],
            Targets => vec![
                A(2, 10),
                A(2, 11),
                A(2, 12),
                A(1, 19),
                A(1, 20),
                A(2, 7),
                A(2, 8),
                A(2, 9),
            ],
            Joining => region(&[44, 45]),
            ControlRoom => vec![A(0, 15), A(0, 16), A(0, 17), A(0, 18)],
            Analysis => vec![A(7, 52), A(7, 53), A(0, 14), A(7, 30), A(7, 26), A(7, 20)],
            Point => vec![A(2, 16), A(2, 17)],
            Magnet => (0..rulers::GRIDS.len()).map(|k| A(9, k)).collect(),
            Timing => vec![A(2, 21), A(2, 22), A(7, 29), A(7, 28)],
            Header(7) | Body => vec![
                A(1, 13),
                A(7, 18),
                A(7, 31),
                S(crate::tr("Правка"), Edit),
                S(crate::tr("Положение"), Position),
                S(crate::tr("Слои"), Layers),
                S(crate::tr("Выделения"), Select),
                S(crate::tr("Усиление"), Level),
                S(crate::tr("Фейды"), Fades),
                S(crate::tr("Продублировать"), Copies),
                A(7, 44),
                A(7, 45),
                S(crate::tr("Обрезать"), Trim),
                A(7, 26),
                A(7, 30),
                A(7, 52),
                A(7, 53),
                A(7, 9),
            ],
            Header(5) => [
                0, 1, 2, 3, 4, 5, 6, 7, 8, 14, 15, 16, 17, 12, 13, 9, 10, 11, 18, 19, 21, 20,
            ]
            .into_iter()
            .map(|j| A(5, j))
            .collect(),
            Header(i) => (0..Live::captions(i).len()).map(|j| A(i, j)).collect(),
            // The empty lane is the track canvas, not the header strip.
            // gtk2_ardour/editor.cc build_track_context_menu, Ardour 9.8.
            EmptyLane | Frozen => {
                let mut entries = vec![
                    S(crate::tr("Проигрывание"), Playback),
                    S(crate::tr("Выделить"), Select),
                    S(crate::tr("Правка"), Edit),
                    A(3, 23),
                    A(3, 24),
                    S(crate::tr("Толкнуть"), Nudge),
                    A(3, 22),
                ];
                if matches!(self, Frozen) {
                    entries.insert(0, S(crate::tr("Область"), Body))
                }
                entries
            }
            Context => vec![
                S(crate::tr("Область"), Body),
                S(crate::tr("Проигрывание"), Playback),
                S(crate::tr("Выделить"), Select),
                S(crate::tr("Правка"), Edit),
                A(7, 15),
                S(crate::tr("Толкнуть"), Nudge),
                A(7, 0),
                A(7, 2),
                A(7, 31),
                A(3, 22),
            ],
            Playback => vec![A(1, 13), A(1, 14), A(1, 15), A(1, 16), A(1, 21)],
            Select => vec![A(2, 10), A(2, 11), A(2, 12), A(1, 19), A(1, 20), A(2, 9)],
            Edit => region(&[0, 2, 13, 14, 15, 27, 28, 29, 9]),
            Level => region(&[21, 2, 20, 3, 4, 46, 47, 19, 12]),
            Fades => region(&[5, 6, 7, 8, 10, 11, 22, 23, 24]),
            Copies => region(&[1, 25]),
            Trim => region(&[48, 49, 50, 51]),
            Nudge => region(&[32, 33, 34, 35]),
            Layers => region(&[36, 37, 38, 39, 21]),
            Position => vec![
                A(7, 40),
                A(7, 41),
                A(7, 42),
                A(7, 43),
                S(crate::tr("Толкнуть"), Nudge),
                A(7, 54),
                A(7, 55),
            ],
        }
    }
    fn size(self) -> (f32, f32) {
        match self {
            Self::Context => (200., 17.5),
            Self::EmptyLane | Self::Frozen => (222., 17.5),
            Self::Header(7) => (312., 17.5),
            Self::Body => (302., 17.5),
            Self::Header(cinema::MAIN) => (356., 30.),
            Self::Header(0) => (393., 17.5),
            Self::Header(1) => (312., 19.),
            Self::Header(19) => (338., 20.),
            Self::Header(20) => (172., 20.),
            Self::Header(22) => (282., 22.),
            Self::Header(21) => (226., 17.5),
            Self::Header(2) => (421., 17.5),
            Self::Header(3) => (323., 17.5),
            Self::Header(4) => (379., 17.5),
            Self::Automation | Self::Magnification => (345., 17.5),
            Self::Anchor | Self::Scales | Self::Primary | Self::Secondary => (218., 17.5),
            Self::Heights => (258., 17.5),
            Self::Targets => (308., 17.5),
            Self::Magnet => (180., 17.5),
            Self::Level => (220., 17.5),
            Self::Header(_) => (288., 26.),
            _ => (272., 18.),
        }
    }
    fn line(self, n: usize) -> bool {
        match self {
            Self::Context => matches!(n, 1 | 4 | 5 | 6),
            Self::EmptyLane => matches!(n, 3 | 5 | 6),
            Self::Frozen => matches!(n, 1 | 4 | 6 | 7),
            Self::Header(7) | Self::Body => matches!(n, 1 | 3 | 10 | 12 | 14),
            Self::Header(4) => matches!(n, 1 | 3 | 6 | 9 | 11 | 12 | 18),
            Self::Magnification => matches!(n, 3 | 6),
            Self::WaveSettings => n == 5,
            Self::Anchor => n == 6,
            Self::Panning => n == 4,
            Self::Header(3) => matches!(n, 2 | 6 | 8 | 11 | 13),
            Self::Heights => matches!(n, 1 | 6 | 8),
            Self::Header(2) => matches!(n, 2 | 4 | 7 | 8 | 13 | 15 | 18 | 20),
            Self::Targets => matches!(n, 3 | 5 | 7),
            Self::Magnet => matches!(n, 6 | 10),
            Self::Header(cinema::MAIN) => matches!(n, 3 | 8 | 10),
            Self::Header(0) => matches!(n, 4 | 8 | 10),
            Self::Header(15) => n == 7,
            Self::Header(16) => matches!(n, 2 | 5),
            Self::Header(22) => matches!(n, 2 | 6 | 8),
            Self::Header(19) => matches!(n, 4 | 6 | 8),
            Self::Header(18) => matches!(n, 1 | 4 | 10),
            Self::Header(1) => matches!(n, 5 | 9 | 13 | 19 | 23 | 26),
            Self::Edit => matches!(n, 2 | 5 | 8),
            Self::Fades => matches!(n, 2 | 4 | 6),
            Self::Layers => n == 4,
            _ => false,
        }
    }
    fn y(self, n: usize) -> f32 {
        1. + n as f32 * self.size().1 + (1..=n).filter(|i| self.line(*i)).count() as f32 * 4.
    }
}
#[derive(Clone, Copy)]
struct Place {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    left: bool,
}
impl Place {
    fn fit(
        page: PageId,
        n: usize,
        anchor: (f32, f32),
        parent: Option<Self>,
        size: (f32, f32),
    ) -> Self {
        let w = page.size().0.min(size.0);
        let h = (page.y(n) + 1.).min(size.1);
        let (x, left) = if let Some(p) = parent {
            let left = if p.left {
                p.x >= w
            } else {
                p.x + p.w + w > size.0 && p.x >= w
            };
            if left {
                (p.x - w + 1., true)
            } else {
                (p.x + p.w - 1., false)
            }
        } else {
            (anchor.0, false)
        };
        let top = if parent.is_some() {
            anchor.1 - 1.
        } else {
            anchor.1
        };
        Self {
            x: x.clamp(0., size.0 - w),
            y: top.clamp(0., size.1 - h),
            w,
            h,
            left,
        }
    }
}
impl Live {
    pub(super) fn dismiss_menu(&mut self) {
        self.menus.cue = None;
        self.menus.port = None;
        self.menu = None;
        self.menu_sample = None;
        self.menus.path.clear();
        self.menus.hover = None;
    }
    pub(super) fn open_header(&mut self, i: usize, mouse: Point<Pixels>) {
        self.floating = None;
        self.menu_at = self
            .menus
            .bounds
            .borrow()
            .get(BAR_ORDER.iter().position(|v| *v == i).unwrap_or_default())
            .map_or(mouse, |b| b.bottom_left());
        if self.cinema() {
            self.menu_at = point(px(8.), px(cinema::TITLE));
        }
        self.menus.begin(false, mouse);
        self.menu = Some(i);
        self.menu_sample = None;
    }
    fn first_page(&self, i: usize) -> PageId {
        if i == 14 {
            PageId::Anchor
        } else if self.menus.context && !matches!(i, 19 | 22) {
            if self.menus.empty_lane {
                PageId::EmptyLane
            } else if self.state.as_ref().is_some_and(|s| {
                s.music
                    .console
                    .iter()
                    .any(|r| r.id == self.selected && r.frozen)
            }) {
                PageId::Frozen
            } else {
                PageId::Context
            }
        } else {
            PageId::Header(i)
        }
    }
    pub(super) fn arrange_region(&mut self, j: usize) {
        let Some((s, r, h)) = self.active_clip() else {
            return;
        };
        if self.edit.objects().len() > 1 {
            self.status = crate::tr("Сначала выберите один регион").into();
            return;
        }
        let id = &r.id;
        let command = match j {
            36..=39 => {
                json!({"op":"clip.layer","region":id,"direction":(["top","up","down","bottom"][j-36])})
            }
            40 => json!({"op":"clip.position_lock","region":id,"enabled":!h.position_locked}),
            41 => json!({"op":"clip.sync","region":id,"at":self.edit_point(s)}),
            42 => {
                if let Some(t) = h.sync {
                    self.send(Action::Seek(t))
                }
                return;
            }
            43 => json!({"op":"clip.clear_sync","region":id}),
            54 | 55 => {
                let marks = s.model.capture_marks(&h.sources);
                if let Some(t) = marks.jump(
                    r.offset,
                    r.length,
                    r.start,
                    s.snap.session.transport.sample,
                    j == 55,
                ) {
                    self.send(Action::Seek(t))
                }
                return;
            }
            _ => return,
        };
        self.send(Action::Clip(command))
    }
    fn available(&self, item: Item) -> bool {
        let editor = matches!(self.views.current.page, Page::Editor | Page::Split);
        let clip = editor && self.active_clip().is_some() && !self.edit.is_automation();
        let midi = editor && self.active_midi().is_some() && self.edit.range.is_none();
        let range = editor && self.edit.range.is_some();
        let state = self.state.as_ref();
        match item {
            Item::Sub(_, page) => page.rows().into_iter().any(|child| self.available(child)),
            Item::Action(23, j) => self.mode_available(j),
            Item::Action(22, j) => self.note_available(j),
            Item::Action(21, j) => {
                editor && self.gesture.is_none() && (j % 2 == 0 || self.has_editor_view(j / 2 + 1))
            }
            Item::Action(0, 9..=11) => self.can_startup(),
            Item::Action(0, 8) => self.can_import(),
            Item::Action(1, 2 | 3) => state.is_some_and(|s| {
                s.regions.iter().any(|r| {
                    if matches!(item, Item::Action(1, 2)) {
                        r.start < s.snap.session.transport.sample
                    } else {
                        r.start > s.snap.session.transport.sample
                    }
                })
            }),
            Item::Action(1, 7 | 8) => state.is_some_and(|s| {
                s.music.markers.iter().any(|r| {
                    if matches!(item, Item::Action(1, 7)) {
                        r.frame < s.snap.session.transport.sample
                    } else {
                        r.frame > s.snap.session.transport.sample
                    }
                })
            }),
            Item::Action(15, 0..=6) => self.can_shuttle(),
            Item::Action(18, 10) => self.arming || state.is_some_and(|s| s.punch.is_some()),
            Item::Action(18, 0..=3) => state.is_some_and(|s| {
                let t = &s.snap.session.transport;
                let play = matches!(item, Item::Action(18, 0));
                !self.waiting
                    && self.can_shuttle()
                    && (t.stopped || t.rolling && matches!(item, Item::Action(18, 1)))
                    && (play
                        || (self.input.is_some() || !self.record_targets.is_empty())
                            && (matches!(item, Item::Action(18, 1))
                                || !s.music.punch_in && !s.music.punch_out))
            }),
            Item::Action(16, n) => self.fader_menu_available(n),
            Item::Action(17, n) => self.fader_menu_available(fader_pass::STRIP_ACTION[n]),
            Item::Action(1, 13..=15) => {
                editor && state.is_some_and(|s| self.edit_extent(s).is_some())
            }
            Item::Action(1, 16 | 19) => state.is_some_and(|s| s.music.cycle.is_some()),
            Item::Action(1, 20 | 23..=25) => state.is_some_and(|s| s.music.punch_range.is_some()),
            Item::Action(9, k) => {
                state.is_some_and(|s| s.music.simple || !rulers::GRIDS[k].0.musical())
            }
            Item::Action(2, 14) => midi || clip || range || self.edit.curve.is_some(),
            Item::Action(2, 15) => midi || clip || (range && !self.edit.is_automation()),
            Item::Action(2, 19) => editor,
            Item::Action(2, 21 | 22) => range && !self.edit.is_automation(),
            Item::Action(2, 0) => self.state.as_ref().is_some_and(|s| s.snap.session.undo),
            Item::Action(2, 1) => self.state.as_ref().is_some_and(|s| s.snap.session.redo),
            Item::Action(0, 20) => state.is_some_and(|s| {
                s.snap.session.transport.stopped && s.punch.is_none() && !self.waiting
            }),
            Item::Action(0, 19) => state.is_some_and(|s| s.music.properties.is_some()),
            Item::Action(0, 14 | 15) => self.can_measure(),
            Item::Action(0, 16..=18) => state.is_some_and(|s| s.music.room.is_some()),
            Item::Action(0, 13) => state.is_some_and(|s| {
                s.music
                    .console
                    .iter()
                    .any(|r| !r.master && r.midi_outputs == 1)
            }),
            Item::Action(0, 12) | Item::Action(19, 7) => {
                self.can_import() && state.is_some_and(|s| s.film.is_none())
            }
            Item::Action(5, 21) => {
                state.is_some_and(|s| s.notes.is_some()) && !self.arming && !self.waiting
            }
            Item::Action(19, j) => self.cue_enabled(j),
            Item::Action(20, _) => state.is_some_and(|s| s.cues.is_some()),
            Item::Action(1, 4 | 28 | 29) => self.state.as_ref().is_some_and(|s| s.cues.is_some()),
            Item::Action(2, 2 | 3) => clip || range || self.edit.curve.is_some(),
            Item::Action(2, 5) => self.selections.can_undo(),
            Item::Action(2, 6) => self.selections.can_redo(),
            Item::Action(2, 11 | 12) | Item::Action(3, 7 | 8) => self.edit.range.is_some(),
            Item::Action(4, 18) => editor && state.is_some_and(|s| self.edit_extent(s).is_some()),
            Item::Action(4, 19) => editor && self.last_zoom.is_some(),
            Item::Action(4, 25 | 26) => {
                editor
                    && state.is_some_and(|s| s.model.tracks.iter().any(|t| t.id == self.selected))
            }
            Item::Action(4, 15..=17 | 21..=24 | 27..=29) => editor,
            Item::Action(4, 32) => self.views.current.wave < 8,
            Item::Action(4, 33) => self.views.current.wave > 1,
            Item::Action(4, 34) => self.views.current.wave != 1,
            Item::Action(13, k) => {
                let mut t = self.views.current.timing;
                let name = rulers::PANELS[k].0;
                t.set(name, !t.visible(name));
                t.valid()
            }
            Item::Action(3, 11) => editor,
            Item::Action(3, 12) => state.is_some_and(|s| {
                s.music.console.iter().any(|r| {
                    self.selected_lane(&r.id)
                        && (self.armed_for(&r.id) || r.recordable && !r.record_safe)
                })
            }),
            Item::Action(3, 13 | 14) => state.is_some_and(|s| {
                s.music.console.iter().any(|r| {
                    self.selected_lane(&r.id)
                        && (matches!(item, Item::Action(3, 14)) || (!r.master && !r.safe))
                })
            }),
            Item::Action(3, 23 | 24) => {
                self.can_import()
                    && self.menu_sample.is_some_and(|at| {
                        state.is_some_and(|s| {
                            s.music.console.iter().any(|r| {
                                r.id == self.selected && !r.frozen && !r.bus && !r.midi_track
                            })
                        }) && (matches!(item, Item::Action(3, 24))
                            || self.chosen_material(at).is_some())
                    })
            }
            Item::Action(3, 22) => state.is_some_and(|s| {
                s.punch.is_none()
                    && s.snap.session.transport.stopped
                    && !self.waiting
                    && s.music.console.iter().any(|r| {
                        r.id == self.selected
                            && !r.midi_track
                            && !r.bus
                            && (r.frozen
                                || (r.active
                                    && r.playlists.iter().any(|p| p.active && p.regions > 0)))
                    })
            }),
            Item::Action(3, 19..=21) => state.is_some_and(|s| {
                s.punch.is_none()
                    && s.snap.session.transport.stopped
                    && s.music
                        .console
                        .iter()
                        .any(|r| !r.master && self.selected_lane(&r.id))
            }),
            Item::Action(3, 15..=17) => state.is_some_and(|s| {
                s.music
                    .console
                    .iter()
                    .any(|r| !r.master && self.selected_lane(&r.id))
            }),
            Item::Action(3, 0 | 1 | 18) | Item::Action(10, _) => {
                editor
                    && state.is_some_and(|s| {
                        s.music
                            .console
                            .iter()
                            .any(|r| !r.master && self.selected_lane(&r.id))
                    })
            }
            Item::Action(3, 10) => {
                editor
                    && self
                        .marked_lanes()
                        .iter()
                        .any(|id| self.views.tracks.height(id).is_some())
            }
            Item::Action(4, 6 | 7) => self.views.has_step(matches!(item, Item::Action(4, 7))),
            Item::Action(5, 5) => self
                .state
                .as_ref()
                .is_some_and(|s| !s.music.clips.is_empty()),
            Item::Action(7, 0..=2 | 9 | 18 | 21 | 48 | 49) if midi => true,
            // A frozen render remains selectable for analysis and properties.
            // Suppress destructive shortcuts as well as their menu rows.
            Item::Action(7, j)
                if !matches!(j, 13 | 31 | 52 | 53)
                    && clip
                    && state.is_some_and(|s| {
                        s.music
                            .console
                            .iter()
                            .any(|r| r.frozen && r.id == self.selected)
                    }) =>
            {
                false
            }
            Item::Action(7, 54 | 55) => {
                clip && self.edit.objects().len() <= 1
                    && self.active_clip().is_some_and(|(s, r, h)| {
                        s.punch.is_none()
                            && !s
                                .model
                                .capture_marks(&h.sources)
                                .visible(r.offset, r.length)
                                .is_empty()
                    })
            }
            Item::Action(7, 53) => (clip || range) && self.analysis_query(true).is_ok(),
            Item::Action(7, 52) => (clip || range) && self.can_compare(),
            Item::Action(7, 15) => editor,
            Item::Action(7, 1 | 25) => clip || range,
            Item::Action(7, 22) => range && self.audio_range().is_some(),
            Item::Action(7, 42 | 43) if !clip => false,
            Item::Action(7, 42 | 43) => {
                self.active_clip().is_some_and(|(_, _, h)| h.sync.is_some())
            }
            Item::Action(7, 18 | 31 | 36..=41) => clip && self.edit.objects().len() <= 1,
            Item::Action(7, 44) => self.edit.objects().len() >= 2,
            Item::Action(7, 45) => {
                clip && state.is_some_and(|s| {
                    self.edit
                        .objects()
                        .iter()
                        .any(|id| s.shapes.get(id).is_some_and(|h| h.rgroup > 1))
                })
            }
            Item::Action(7, _) => clip,
            _ => true,
        }
    }
    pub(super) fn run_shortcut(
        &mut self,
        i: usize,
        j: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menus.cue = None;
        let action = Item::Action(i, j);
        self.menu_sample = None;
        if self.available(action)
            || matches!((i, j), (18, 1..=3) | (1, 27))
                && (self.arming || self.state.as_ref().is_some_and(|s| s.punch.is_some()))
        {
            self.menu_action(i, j, w, cx);
        } else {
            self.status = crate::i18n::message(
                "Сейчас недоступно · {}",
                &[format_args!("{}", crate::tr(Self::captions(i)[j].0))],
            );
        }
    }
    fn run_item(&mut self, item: Item, w: &mut Window, cx: &mut Context<Self>) {
        if let Item::Action(i, j) = item
            && self.available(item)
        {
            self.menu = None;
            self.menus.path.clear();
            self.menus.hover = None;
            self.menu_action(i, j, w, cx);
            self.menus.cue = None;
            self.menu_sample = None;
        }
    }
    fn header_step(&mut self, forward: bool) {
        if self.menus.context || self.menu == Some(cinema::MAIN) {
            return;
        }
        let k = BAR_ORDER
            .iter()
            .position(|id| Some(*id) == self.menu)
            .unwrap_or_default();
        let k = (k + if forward { 1 } else { BAR_ORDER.len() - 1 }) % BAR_ORDER.len();
        self.open_header(BAR_ORDER[k], self.pointer.unwrap_or(self.menu_at));
        let rows = self.first_page(BAR_ORDER[k]).rows();
        if let Some(first) = rows.iter().position(|item| self.available(*item)) {
            self.menus.focus(0, first, false)
        }
    }
    pub(super) fn menu_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let Some(i) = self.menu else {
            if key.key == "f10"
                && key.modifiers.shift
                && !key.modifiers.alt
                && !key.modifiers.control
                && self.floating.is_none()
                && self.inspector.is_none()
                && self.channels.is_none()
                && self.duplicate.is_none()
                && self.removing.is_none()
                && self.export_dialog.is_none()
                && self.numeric.is_none()
                && self.gesture.is_none()
                && matches!(self.views.current.page, Page::Editor | Page::Split)
                && let Some((s, _, _)) = self.active_clip()
            {
                let t = self.edit_point(s);
                let at = self.pointer.unwrap_or(point(px(300.), px(220.)));
                self.menus.begin(true, at);
                self.menu = Some(7);
                self.menu_at = at;
                self.menu_sample = Some(t);
                self.menus.focus(0, 0, false);
                return true;
            }
            return false;
        };
        if i == 8 {
            if key.key == "escape" {
                self.dismiss_menu()
            }
            return true;
        }
        self.menus.hover = None;
        let depth = self.menus.path.len().saturating_sub(1);
        let mut page = self.first_page(i);
        for n in self.menus.path.iter().take(depth) {
            let Some(sub) = n
                .and_then(|n| page.rows().get(n).copied())
                .and_then(Item::child)
            else {
                self.dismiss_menu();
                return true;
            };
            page = sub
        }
        let rows = page.rows();
        let index = self.menus.path.last().copied().flatten();
        match key.key.as_str() {
            "up" | "down" | "home" | "end" => {
                let len = rows.len();
                let next = match key.key.as_str() {
                    "end" => len - 1,
                    "home" => 0,
                    "up" => (index.unwrap_or(0) + len - 1) % len,
                    _ => index.map_or(0, |n| (n + 1) % len),
                };
                let reverse = matches!(key.key.as_str(), "up" | "end");
                let step = if reverse { len - 1 } else { 1 };
                if let Some(n) = (0..len)
                    .map(|d| (next + d * step) % len)
                    .find(|&n| self.available(rows[n]))
                {
                    self.menus.focus(depth, n, false)
                }
            }
            "escape" | "left" if depth > 0 => {
                self.menus.path.pop();
            }
            "escape" => self.dismiss_menu(),
            "left" => self.header_step(false),
            "right" | "enter" | "space" => {
                let Some(n) = index.or_else(|| rows.iter().position(|row| self.available(*row)))
                else {
                    if key.key == "right" && depth == 0 {
                        self.header_step(true);
                    }
                    return true;
                };
                if let Some(sub) = rows[n].child()
                    && let Some(first) = sub.rows().iter().position(|row| self.available(*row))
                {
                    self.menus.focus(depth, n, true);
                    self.menus.focus(depth + 1, first, false);
                } else if key.key == "right" {
                    if depth == 0 {
                        self.header_step(true)
                    }
                } else if !event.is_held {
                    self.run_item(rows[n], w, cx)
                }
            }
            _ => (),
        }
        true
    }
    fn hover_menu(
        &mut self,
        depth: usize,
        n: usize,
        child: bool,
        mouse: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !self.menus.moved(mouse) {
            return;
        }
        let nav = &mut self.menus;
        if nav.path.get(depth) == Some(&Some(n)) && (!child || nav.path.len() > depth + 1) {
            nav.hover = None;
        } else if nav.path.len() <= depth + 1 {
            nav.focus(depth, n, child);
            cx.notify()
        } else if nav.hover != Some((depth, n)) {
            // Leave time to cross adjacent rows on a diagonal into an open child.
            nav.hover = Some((depth, n));
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let _ = this.update(cx, |v, cx| {
                    if v.menu.is_some() && v.menus.hover == Some((depth, n)) {
                        v.menus.focus(depth, n, child);
                        cx.notify()
                    }
                });
            })
            .detach()
        }
    }
    fn menu_label(&self, item: Item) -> (SharedString, SharedString, bool) {
        match item {
            Item::Sub(name, sub) => {
                let title = if sub == PageId::Body {
                    let n = self.edit.objects().len();
                    if n > 1 {
                        crate::i18n::message("Области ({n})", &[format_args!("{n}")]).into()
                    } else if let Some((_, _, r)) = self.active_clip() {
                        r.name.clone().into()
                    } else {
                        name.into()
                    }
                } else {
                    name.into()
                };
                (title, "▸".into(), false)
            }
            Item::Action(21, j) => {
                let n = j / 2 + 1;
                if j % 2 == 0 {
                    (
                        crate::i18n::message("Сохранить вид {n}", &[format_args!("{n}")]).into(),
                        format!("Ctrl+F{n}").into(),
                        false,
                    )
                } else {
                    (
                        crate::i18n::message("Перейти к виду {n}", &[format_args!("{n}")]).into(),
                        format!("F{n}").into(),
                        self.has_editor_view(n),
                    )
                }
            }
            Item::Action(i, j) => {
                let (title, key) = match (i, j, self.menu_sample.is_some()) {
                    (9, k, _) => (rulers::GRIDS[k].1, ""),
                    (11 | 12, k, _) => (rulers::CLOCKS[k].1, ""),
                    (13, k, _) => (rulers::PANELS[k].1, ""),
                    (14, k, _) => (navigation::FOCUS[k].1, ""),
                    (10, k, _) => (rulers::HEIGHTS[k].0, ""),
                    (3, 22, _)
                        if self.state.as_ref().is_some_and(|s| {
                            s.music
                                .console
                                .iter()
                                .any(|r| r.id == self.selected && r.frozen)
                        }) =>
                    {
                        (crate::tr("Разморозить"), "")
                    }
                    (7, 0, true) => (crate::tr("Разделить здесь"), "S"),
                    (7, 15, true) => (crate::tr("Вставить здесь"), "Ctrl+V"),
                    (7, 5, true) => (crate::tr("Фейд входа до этой точки"), "I"),
                    (7, 6, true) => (crate::tr("Фейд выхода от этой точки"), "U"),
                    (7, 21, _) => (crate::tr("Непрозрачно"), "Alt+0"),
                    (7, 2, _) => (crate::tr("Молча"), "Alt+1"),
                    (7, 12, _) => (crate::tr("Огибающая активна"), ""),
                    (7, 19, _) => (crate::tr("Инвертировать полярность"), ""),
                    (7, 3, _) => (crate::tr("Усилить на 1 дБ"), "Alt+6"),
                    (7, 4, _) => (crate::tr("Ослабить на 1 дБ"), "Alt+7"),
                    (1, 13, _) if self.menus.context => {
                        (crate::tr("Воспроизвести выбранные области"), "H")
                    }
                    _ => Self::captions(i)[j],
                };
                let checked = if i == 7 {
                    self.active_clip().is_some_and(|(_, r, h)| match j {
                        2 => r.muted,
                        12 => h.enabled,
                        19 => r.gain < 0.,
                        21 => h.opaque,
                        40 => h.position_locked,
                        _ => false,
                    })
                } else {
                    self.checked_menu(i, j)
                };
                (
                    crate::tr(title).into(),
                    self.views.current.bindings.hint(i, j, key),
                    checked,
                )
            }
        }
    }
    pub(super) fn popup(&self, cx: &Context<Self>, i: usize) -> Div {
        if i == 8 {
            return self.browser_menu(cx);
        }
        let mut layer = div().absolute().inset_0().child(
            div()
                .absolute()
                .top(px(if self.menus.context {
                    0.
                } else if self.cinema() {
                    cinema::TITLE
                } else if self.expanded_header {
                    49.
                } else {
                    28.
                }))
                .bottom_0()
                .left_0()
                .right_0()
                .occlude()
                .on_any_mouse_down(cx.listener(|v, _, _, cx| {
                    cx.stop_propagation();
                    v.dismiss_menu();
                    cx.notify()
                })),
        );
        let mut page = self.first_page(i);
        let mut anchor = (f32::from(self.menu_at.x), f32::from(self.menu_at.y));
        let mut parent = None;
        for (depth, focus) in self.menus.path.iter().copied().enumerate() {
            let rows = page.rows();
            let rect = Place::fit(page, rows.len(), anchor, parent, self.dimensions);
            let step = page.size().1;
            let mut list = stack()
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.w))
                .h(px(rect.h))
                .bg(rgb(if self.cinema() {
                    self.colors().panel
                } else {
                    BAR
                }))
                .border_1()
                .border_color(rgb(if self.cinema() {
                    self.colors().edge
                } else {
                    0x282828
                }))
                .when(self.cinema(), |b| b.rounded(px(7.)))
                .shadow_lg()
                .occlude();
            for (n, item) in rows.iter().copied().enumerate() {
                if page.line(n) {
                    list = list.child(
                        div()
                            .flex_none()
                            .h(px(4.))
                            .pt(px(1.))
                            .child(div().h(px(1.)).bg(rgb(0x282828))),
                    );
                }
                let (title, key, checked) = self.menu_label(item);
                let child = item.child().is_some();
                let enabled = self.available(item);
                let hot = enabled && focus == Some(n);
                let ink = if !enabled {
                    0x929292
                } else if self.cinema() {
                    self.colors().text
                } else if hot {
                    0xffffff
                } else {
                    INK
                };
                list = list.child(
                    row()
                        .h(px(step))
                        .when(enabled, |d| d.cursor_pointer())
                        .when(hot && self.cinema(), |b| {
                            b.bg(rgb(self.colors().hot())).rounded(px(4.))
                        })
                        .when(hot && !self.cinema(), |b| b.bg(shade(0x6bb2cd, 0x3784a1)))
                        .px(px(4.))
                        .text_size(px(11.))
                        .when(page == PageId::Header(cinema::MAIN), |b| {
                            b.text_size(px(13.)).pr_3()
                        })
                        .line_height(px(step))
                        .child(
                            label(if checked { "✓" } else { "" }, ink)
                                .w(px(10.))
                                .flex_none(),
                        )
                        .child(label(title, ink).flex_1().min_w_0().truncate())
                        .child(label(key, ink).flex_none())
                        .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                            v.hover_menu(depth, n, child && enabled, e.position, cx)
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |v, _, w, cx| {
                                cx.stop_propagation();
                                if !enabled {
                                    return;
                                }
                                if child {
                                    v.menus.focus(depth, n, true)
                                } else {
                                    v.run_item(item, w, cx)
                                }
                                cx.notify()
                            }),
                        ),
                );
            }
            if page.y(rows.len()) + 1. > rect.h {
                layer = layer.child(list.id(("edit-popup", i * 8 + depth)).overflow_y_scroll())
            } else {
                layer = layer.child(list)
            }
            let Some(n) = focus else { break };
            let Some(child) = rows.get(n).copied().and_then(Item::child) else {
                break;
            };
            anchor = (rect.x, rect.y + page.y(n));
            parent = Some(rect);
            page = child;
        }
        layer
    }
}
#[cfg(test)]
mod tests {
    use super::{Item, Live, PageId, Place};
    #[test]
    fn cascade_stays_on_screen_from_either_edge() {
        for size in [(1030., 670.), (1920., 1036.)] {
            for x in [0., size.0 / 2., size.0] {
                let mut p = None;
                for page in [
                    PageId::Context,
                    PageId::Body,
                    PageId::Position,
                    PageId::Nudge,
                ] {
                    let rect = Place::fit(page, page.rows().len(), (x, size.1 - 20.), p, size);
                    if let Some(prev) = p {
                        assert!(rect.x + rect.w <= prev.x + 1. || rect.x >= prev.x + prev.w - 1.);
                    }
                    assert!(rect.x >= 0. && rect.x + rect.w <= size.0);
                    assert!(rect.y >= 0. && rect.y + rect.h <= size.1);
                    p = Some(rect)
                }
            }
        }
    }
    #[test]
    fn region_groups_keep_all_edit_commands_reachable() {
        let mut pages = vec![
            PageId::Context,
            PageId::EmptyLane,
            PageId::Frozen,
            PageId::Header(7),
        ];
        let mut reachable = std::collections::BTreeSet::new();
        while let Some(page) = pages.pop() {
            for row in page.rows() {
                match row {
                    Item::Sub(_, sub) => pages.push(sub),
                    Item::Action(i, j) => {
                        assert!(!Live::captions(i)[j].0.is_empty());
                        if i == 7 {
                            reachable.insert(j);
                        }
                    }
                }
            }
        }
        assert_eq!(
            reachable,
            (0..Live::captions(7).len())
                .filter(|n| !matches!(n, 16 | 17))
                .collect()
        )
    }
}
