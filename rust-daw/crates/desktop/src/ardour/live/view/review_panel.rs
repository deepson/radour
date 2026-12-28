// SPDX-License-Identifier: GPL-3.0-or-later
//! One local review list for the current snapshot. Selected rows are keyed
//! by ID so an undo or an external status change cannot retarget a click.
use super::super::notes::Location;
use super::*;
mod still;
#[cfg(test)]
mod tests;
use daw_lab_core::review::notes::{Note, NoteList, Target};
use daw_lab_core::review::picture::{FULL, FrameIndex};

const PAGE: usize = 6;
struct Paste {
    id: String,
    text: String,
    frame: u64,
    change: Value,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum FindOpen {
    Previous,
    Next,
    Missing,
}

impl FindOpen {
    fn matches(
        self,
        location: Result<Location<'_>, &'static str>,
        end: i64,
        visible: impl FnOnce(&str) -> bool,
    ) -> bool {
        match location {
            Err(_) => self == Self::Missing,
            Ok(loc) => self != Self::Missing && loc.jump_error(end, visible).is_none(),
        }
    }
}

pub(super) struct Panel {
    id: String,
    open_only: bool,
    paste: Option<Paste>,
    message: Option<String>,
    picture: Option<still::Still>,
}
fn notes(s: &State) -> &[Note] {
    s.notes.as_ref().map_or(&[], |d| d.book.notes())
}
fn caption(s: &State, target: &Target) -> String {
    s.target_location(target)
        .map_or_else(str::to_owned, |loc| loc.caption(s))
}

impl Location<'_> {
    fn label(self, rate: u32) -> String {
        match self {
            Self::Text => crate::tr("Текст").into(),
            Self::Take(..) => crate::tr("Дубль").into(),
            Self::Cue { changed: true, .. } => crate::tr("Текст изменён").into(),
            Self::Cue { .. } => crate::tr("Реплика").into(),
            Self::Frame(mark, pos) if mark.original_frame != pos.frame => crate::i18n::message(
                "Кадр {} → {}",
                &[
                    format_args!("{}", mark.original_frame),
                    format_args!("{}", pos.frame),
                ],
            ),
            Self::Frame(_, pos) => {
                crate::i18n::message("Кадр {}", &[format_args!("{}", pos.frame)])
            }
            Self::Audio { start, .. } => clock(start, rate),
        }
    }

    fn caption(self, s: &State) -> String {
        let session = &s.snap.session;
        let rate = session.rate;
        match self {
            Self::Text => crate::tr("Без привязки ко времени").into(),
            Self::Take(r, [a, b]) => crate::i18n::message(
                "Дубль  ·  {} – {}  ·  {}",
                &[
                    format_args!("{}", clock(a, rate)),
                    format_args!("{}", clock(b, rate)),
                    format_args!("{}", s.shapes[&r.id].name),
                ],
            ),
            Self::Cue { sheet, index, .. } => {
                let row = sheet.row(index);
                let time = clock(sheet.bounds(index).0 as u64, rate);
                let excerpt = row
                    .text
                    .chars()
                    .take(80)
                    .collect::<String>()
                    .replace('\n', " ");
                format!("{}  ·  {time}  {}  {excerpt}", self.label(rate), row.actor)
            }
            Self::Frame(mark, pos) => {
                let area = if mark.area == FULL {
                    crate::tr("Весь кадр")
                } else {
                    crate::tr("Область")
                };
                crate::i18n::message(
                    "{area}   ·   кадр {}   ·   {}   ·   источник {}",
                    &[
                        format_args!("{area}"),
                        format_args!("{}", pos.frame),
                        format_args!("{}", clock(pos.start, rate)),
                        format_args!("{}", mark.source),
                    ],
                )
            }
            Self::Audio { start, end, track } => {
                let lane = track
                    .and_then(|id| session.tracks.iter().find(|r| r.id == id))
                    .map_or(crate::tr("Весь проект"), |r| r.name.as_str());
                crate::i18n::message(
                    "{lane}   ·   {} — {}   ·   {} отсч.",
                    &[
                        format_args!("{lane}"),
                        format_args!("{}", clock(start, rate)),
                        format_args!("{}", clock(end, rate)),
                        format_args!("{}", end - start),
                    ],
                )
            }
        }
    }

    // Older parsers could skip a cue. If a changed row shares all its
    // timing and speaker data with a neighbour, ask for a visual check.
    // The ordinal is still authoritative for ordinary edits of duplicates.
    fn cue_warning(self) -> Option<&'static str> {
        let Self::Cue {
            sheet,
            index,
            changed: true,
        } = self
        else {
            return None;
        };
        let row = sheet.row(index);
        let first = sheet.rows.partition_point(|r| r.start_ms < row.start_ms);
        sheet.rows[first..]
            .iter()
            .take_while(|r| r.start_ms == row.start_ms)
            .filter(|r| r.end_ms == row.end_ms && r.actor == row.actor)
            .nth(1)
            .map(|_| crate::tr("Несколько реплик с тем же временем и говорящим. Сверьте текст."))
    }

    // Test the actual line start, not the pre-roll. A positive lead can be
    // inside the session even when the entire cue lies beyond its end.
    fn jump_error(
        self,
        session_end: i64,
        visible: impl FnOnce(&str) -> bool,
    ) -> Option<&'static str> {
        let (start, track) = match self {
            Self::Text => return Some(crate::tr("У текстового замечания нет позиции")),
            Self::Cue { sheet, index, .. } => (sheet.bounds(index).0 as u64, None),
            Self::Take(r, [start, _]) => (start, Some(r.track_id.as_str())),
            Self::Frame(_, pos) => (pos.start, None),
            Self::Audio { start, track, .. } => (start, track),
        };
        if session_end <= 0 || start >= session_end as u64 {
            return Some(crate::tr("Начало фрагмента за границей сессии"));
        }
        if track.is_some_and(|id| !visible(id)) {
            return Some(crate::tr("Покажите дорожку в редакторе для перехода"));
        }
        None
    }
}

fn missing_label(target: &Target) -> &'static str {
    match target {
        Target::Frame { .. } => crate::tr("Кадр · нет связи"),
        Target::Take { .. } => crate::tr("Дубль · нет связи"),
        Target::Cue { .. } => crate::tr("Реплика · нет связи"),
        Target::Audio { .. } => crate::tr("Звук · нет связи"),
        Target::Text {} => crate::tr("Текст"),
    }
}

fn original(n: &Note) -> String {
    match &n.target {
        Target::Text {} => String::new(),
        Target::Take { mark } => crate::i18n::message(
            "Дубль {}  ·  исходные отсчёты [{}, {})",
            &[
                format_args!("{}", mark.region),
                format_args!("{}", mark.first),
                format_args!("{}", mark.last_exclusive),
            ],
        ),
        Target::Cue { mark } => crate::i18n::message(
            "Исходная реплика № {}",
            &[format_args!("{}", mark.source + 1)],
        ),
        Target::Frame { mark } => crate::i18n::message(
            "Исходный монтаж  ·  кадр {}  ·  источник {}",
            &[
                format_args!("{}", mark.original_frame),
                format_args!("{}", mark.source),
            ],
        ),
        Target::Audio { start, end, .. } => crate::i18n::message(
            "{} — {}  ·  {} Гц",
            &[
                format_args!("{}", clock(*start, n.rate)),
                format_args!("{}", clock(*end, n.rate)),
                format_args!("{}", n.rate),
            ],
        ),
    }
}

impl Panel {
    fn list<'a>(&self, rows: &'a [Note]) -> NoteList<'a> {
        NoteList::new(rows, &self.id, self.open_only)
    }
    fn index(&self, s: &State) -> Option<usize> {
        self.list(notes(s)).selected()
    }
    fn filter(&mut self, open_only: bool) {
        self.open_only = open_only;
        self.message = None;
    }
    fn select(&mut self, id: String) {
        self.message = None;
        self.id = id;
    }
    pub(super) fn new(s: &State) -> Self {
        Self {
            open_only: false,
            picture: None,
            paste: None,
            message: None,
            id: s
                .notes
                .as_ref()
                .and_then(|d| d.book.initial_note())
                .map_or_else(String::new, |n| n.id.clone()),
        }
    }
    pub(super) fn status(&self, s: &State) -> Value {
        let rows = notes(s);
        json!({"total":rows.len(),"open":rows.iter().filter(|n|!n.resolved).count(),
            "paste_frame":self.paste.as_ref().map(|p|p.frame),
            "still":self.picture.as_ref().map(still::Still::status),"id":self.index(s).map(|i|&rows[i].id)})
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let rows = notes(s);
        if let Some(editor) = &self.picture {
            return editor.draw(v, s, cx);
        }
        if let Some(paste) = &self.paste {
            let ready =
                v.review_ready(s) && s.note_token().is_some_and(|t| paste.change["token"] == t);
            let panel = stack()
                .relative()
                .left(v.modal_shift.x)
                .top(v.modal_shift.y)
                .child(v.dialog_title(
                    cx,
                    crate::tr("Замечание из другого монтажа"),
                    Live::cancel_note_paste,
                ))
                .p_2()
                .gap_1()
                .w(px(518.))
                .max_w_full()
                .rounded(px(7.))
                .shadow_lg()
                .bg(dialog_style::raised(BAR))
                .border_1()
                .border_color(dialog_style::edge(BLACK))
                .child(label(
                    crate::i18n::message(
                        "В этом монтаже  ·  кадр {}",
                        &[format_args!("{}", paste.frame)],
                    ),
                    INK,
                ))
                .child(
                    div()
                        .id("review-paste-details")
                        .h(px(128.))
                        .overflow_y_scroll()
                        .p_2()
                        .bg(dialog_style::entry(BLACK))
                        .rounded(px(4.))
                        .child(label(paste.text.clone(), INK).whitespace_normal()),
                )
                .child(
                    label(
                        if ready {
                            crate::tr("Общий ID. Статус и отмена действуют только в этом монтаже.")
                        } else {
                            crate::tr("Остановите транспорт и повторите вставку.")
                        },
                        MUTED,
                    )
                    .whitespace_normal(),
                )
                .child(
                    pack()
                        .child(div().flex_1())
                        .child(tool(
                            cx,
                            "review-cancel-paste",
                            crate::tr("Отмена"),
                            true,
                            |v, _, _| v.cancel_note_paste(),
                        ))
                        .child(tool(
                            cx,
                            "review-accept-paste",
                            crate::tr("Добавить"),
                            ready,
                            |v, _, _| v.accept_note_paste(),
                        )),
                );
            return div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .bg(dialog_style::scrim(0x00000040))
                .child(panel);
        }
        let view = self.list(rows);
        let active = view.selected().map(|i| &rows[i]);
        let first = view.page_start(PAGE);
        let open = rows.iter().filter(|n| !n.resolved).count();
        let count = if self.open_only { open } else { rows.len() };
        let mut selected_location = None;
        let mut list = stack()
            .h(px(30. * PAGE as f32))
            .bg(dialog_style::entry(BLACK))
            .rounded(px(4.))
            .overflow_hidden();
        for n in view.visible().skip(first).take(PAGE) {
            let id = n.id.clone();
            let location = s.note_location(n);
            let selected = n.id == self.id;
            if selected {
                selected_location = Some(location);
            }
            let text = n.text.replace('\n', " ");
            list = list.child(
                pack()
                    .w_full()
                    .h(px(30.))
                    .px_2()
                    .cursor_pointer()
                    .when(selected, |row| row.bg(dialog_style::selected(0x285473)))
                    .child(
                        label(
                            if n.resolved {
                                crate::tr("Готово")
                            } else {
                                crate::tr("Открыто")
                            },
                            if n.resolved { MUTED } else { GREEN },
                        )
                        .w(px(69.)),
                    )
                    .child(
                        label(
                            location.map_or_else(
                                |_| missing_label(&n.target).into(),
                                |loc| loc.label(n.rate),
                            ),
                            if location.is_ok() { MUTED } else { GOLD },
                        )
                        .text_size(px(12.))
                        .w(px(144.))
                        .flex_none()
                        .truncate(),
                    )
                    .child(label(text, INK).flex_1().min_w_0().truncate())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            let (Some(p), Some(state)) = (&mut v.review_panel, &v.state) else {
                                return;
                            };
                            if !p.list(notes(state)).visible().any(|n| n.id == id) {
                                return;
                            }
                            let same_note = p.id == id;
                            p.select(id.clone());
                            if e.click_count == 2 && same_note {
                                v.jump_note();
                            }
                            cx.notify()
                        }),
                    ),
            );
        }
        if rows.is_empty() {
            list = list
                .items_center()
                .justify_center()
                .child(label(crate::tr("Замечаний пока нет"), INK))
                .child(label(
                    crate::tr("Выделите фрагмент на дорожке или добавьте текст без привязки."),
                    MUTED,
                ));
        }
        if count == 0 && !rows.is_empty() {
            list = list
                .items_center()
                .justify_center()
                .child(label(crate::tr("Все замечания закрыты"), INK))
                .child(label(
                    crate::tr("Выберите «Все», чтобы вернуть замечание в работу."),
                    MUTED,
                ));
        }
        let can_edit = v.review_ready(s);
        let reason = match selected_location {
            Some(Ok(Location::Text)) => None,
            Some(Ok(loc)) => v.jump_error(s, loc),
            Some(Err(message)) => Some(message),
            None if count > 0 && self.open_only => Some(crate::tr(
                "Стрелками выберите открытое замечание. «Все» покажет и закрытые.",
            )),
            None if count > 0 => Some(crate::tr("Выберите замечание из списка")),
            None => None,
        };
        let timed = matches!(selected_location, Some(Ok(loc)) if !matches!(loc, Location::Text))
            && reason.is_none();
        let hint = active.map_or_else(String::new, |n| {
            selected_location
                .and_then(|r| r.ok())
                .map_or_else(|| original(n), |loc| loc.caption(s))
        });
        let copy = active.is_some_and(|n| !n.resolved)
            && matches!(selected_location, Some(Ok(Location::Frame(..))));
        let toggle = active
            .filter(|_| can_edit)
            .map(|n| (n.id.clone(), !n.resolved));
        let jump_id = active.filter(|_| timed).map(|n| n.id.clone());
        let warning = reason.or_else(|| {
            selected_location
                .and_then(|r| r.ok())
                .and_then(Location::cue_warning)
        });
        let can_take = can_edit && v.note_take(s).is_some();
        let can_cue = can_edit && v.note_cue(s).is_some();
        let can_range = can_edit && v.note_range(s).is_some();
        let can_frame = can_edit && s.frame_mark(FULL).is_some();
        let next = first + PAGE < count;
        let footer = if let (Some(message), Some(warning)) = (&self.message, warning) {
            format!("{message}  ·  {warning}")
        } else if let Some(message) = self.message.as_deref().or(warning) {
            message.to_owned()
        } else if !can_edit {
            crate::tr("Для правки остановите транспорт и завершите редактирование").into()
        } else {
            let mut keys = vec![crate::tr("N  ·  Текст")];
            if can_take {
                keys.push(crate::tr("T  ·  К дублю"));
            }
            if can_range {
                keys.push(crate::tr("R  ·  К выделению"));
            }
            if can_cue {
                keys.push(crate::tr("C  ·  Реплика"));
            }
            if can_frame {
                keys.push(crate::tr("F  ·  Кадр"));
            }
            if timed {
                keys.push(crate::tr("Enter  ·  Перейти"));
            }
            keys.push(crate::tr("Esc  ·  Закрыть"));
            keys.join("     ")
        };
        let panel = stack()
            .relative()
            .left(v.modal_shift.x)
            .top(v.modal_shift.y)
            .child(v.dialog_title(cx, crate::tr("Замечания"), Live::close_notes))
            .p_2()
            .gap_1()
            .w(px(586.))
            .max_w_full()
            .rounded(px(7.))
            .shadow_lg()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .child(
                pack()
                    .child(tool(
                        cx,
                        "review-all",
                        crate::i18n::message("Все · {}", &[format_args!("{}", rows.len())]),
                        !self.open_only,
                        |v, _, _| v.filter_notes(false),
                    ))
                    .child(tool(
                        cx,
                        "review-open",
                        crate::i18n::message("Открытые · {open}  (O)", &[format_args!("{open}")]),
                        self.open_only,
                        |v, _, _| v.filter_notes(true),
                    ))
                    .child(div().flex_1())
                    .when(s.film.is_some(), |b| {
                        b.child(tool(
                            cx,
                            "review-copy-frame",
                            crate::tr("Копировать"),
                            copy,
                            |v, _, cx| v.copy_frame_note(cx),
                        ))
                        .child(tool(
                            cx,
                            "review-paste-frame",
                            crate::tr("Вставить…"),
                            can_edit,
                            |v, _, cx| v.prepare_note_paste(cx),
                        ))
                    })
                    .when(count > PAGE, |row| {
                        row.child(
                            label(
                                format!("{} / {}", first / PAGE + 1, count.div_ceil(PAGE)),
                                MUTED,
                            )
                            .text_size(px(12.))
                            .px_1(),
                        )
                    })
                    .child(tool(
                        cx,
                        "review-prev",
                        crate::tr("Назад"),
                        first > 0,
                        |v, _, _| v.step_review_note(-(PAGE as isize)),
                    ))
                    .child(tool(
                        cx,
                        "review-next",
                        crate::tr("Далее"),
                        next,
                        |v, _, _| v.step_review_note(PAGE as isize),
                    )),
            )
            .child(list)
            .child(
                pack()
                    .child(label(crate::tr("По открытым"), MUTED).text_size(px(12.)))
                    .child(div().flex_1())
                    .child(tool(
                        cx,
                        "review-prev-linked",
                        crate::tr("С позицией  Ctrl+↑"),
                        open > 0,
                        |v, _, _| v.find_open_note(FindOpen::Previous),
                    ))
                    .child(tool(
                        cx,
                        "review-next-linked",
                        crate::tr("С позицией  Ctrl+↓"),
                        open > 0,
                        |v, _, _| v.find_open_note(FindOpen::Next),
                    ))
                    .child(tool(
                        cx,
                        "review-unlinked",
                        crate::tr("Без связи  B"),
                        open > 0,
                        |v, _, _| v.find_open_note(FindOpen::Missing),
                    )),
            )
            .child(label(hint, MUTED).truncate().h(px(20.)))
            .child(
                div()
                    .id(SharedString::from(format!("review-detail-{}", self.id)))
                    .h(px(78.))
                    .overflow_y_scroll()
                    .p_1()
                    .bg(dialog_style::entry(BLACK))
                    .rounded(px(4.))
                    .child(
                        label(active.map_or_else(String::new, |n| n.text.clone()), INK)
                            .whitespace_normal(),
                    ),
            )
            .child(
                pack()
                    .child(tool(
                        cx,
                        "review-text",
                        crate::tr("Текст…"),
                        can_edit,
                        |v, _, _| v.write_note(false),
                    ))
                    .when(can_take, |row| {
                        row.child(tool(
                            cx,
                            "review-take",
                            crate::tr("К дублю…"),
                            true,
                            |v, _, _| v.write_take_note(),
                        ))
                    })
                    .when(!can_take || can_range, |row| {
                        row.child(tool(
                            cx,
                            "review-range",
                            crate::tr("К выделению…"),
                            can_range,
                            |v, _, _| v.write_note(true),
                        ))
                    })
                    .when(s.cues.is_some() && s.film.is_none(), |row| {
                        row.child(tool(
                            cx,
                            "review-cue",
                            crate::tr("Реплика…"),
                            can_cue,
                            |v, _, _| v.write_cue_note(),
                        ))
                    })
                    .child(div().flex_1())
                    .when(s.film.is_some(), |row| {
                        row.child(tool(
                            cx,
                            "review-frame",
                            crate::tr("Кадр…"),
                            can_frame,
                            |v, _, _| v.open_still(),
                        ))
                    })
                    .child(
                        tool(
                            cx,
                            "review-jump",
                            crate::tr("Перейти"),
                            timed,
                            move |v, _, _| {
                                if let Some(id) = &jump_id
                                    && v.active_note().is_some_and(|(_, note)| &note.id == id)
                                {
                                    v.jump_note()
                                }
                            },
                        )
                        .when(!timed, |b| b.opacity(0.5).cursor_default()),
                    )
                    .child(tool(
                        cx,
                        "review-status",
                        if active.is_some_and(|n| n.resolved) {
                            crate::tr("Вернуть в работу")
                        } else {
                            crate::tr("Готово")
                        },
                        can_edit && active.is_some(),
                        move |v, _, _| {
                            if let Some((id, resolved)) = &toggle {
                                v.resolve_note(id, *resolved)
                            }
                        },
                    )),
            )
            .child(
                label(footer, if warning.is_some() { GOLD } else { MUTED })
                    .text_size(px(11.))
                    .whitespace_normal(),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
    }
}
impl Live {
    pub(super) fn open_notes(&mut self) {
        if self.state.as_ref().is_none_or(|s| s.notes.is_none()) || self.waiting || self.arming {
            self.status = crate::tr("Замечания недоступны для этой сессии").into();
            return;
        }
        self.reset_modal();
        self.review_panel = self.state.as_deref().map(Panel::new);
    }
    pub(super) fn close_notes(&mut self) {
        self.review_panel = None;
        self.reset_modal();
    }
    fn filter_notes(&mut self, open_only: bool) {
        if let Some(panel) = self.review_panel.as_mut() {
            panel.filter(open_only);
        }
    }
    fn step_review_note(&mut self, by: isize) {
        if let (Some(p), Some(s)) = (&mut self.review_panel, &self.state)
            && let Some(n) = p.list(notes(s)).step(by)
        {
            p.select(n.id.clone());
        }
    }
    // Resolve only on explicit navigation. A split or a move can change the
    // destination since the previous draw. Enter checks it again before seek.
    fn find_open_note(&mut self, kind: FindOpen) {
        let (Some(p), Some(s)) = (&mut self.review_panel, &self.state) else {
            return;
        };
        let tracks = &self.views.tracks;
        // Build at most one source index, and only for a search that reaches
        // picture notes. Never reuse an index across snapshots or commands.
        let index = std::cell::OnceCell::new();
        let next = p.list(notes(s)).find_open(kind != FindOpen::Previous, |n| {
            let frame_index = if matches!(n.target, Target::Frame { .. }) {
                index
                    .get_or_init(|| s.film.as_deref().and_then(FrameIndex::new))
                    .as_ref()
            } else {
                None
            };
            kind.matches(
                s.note_location_with(n, frame_index),
                s.snap.session.end,
                |id| !tracks.hidden(id),
            )
        });
        if let Some(note) = next {
            p.select(note.id.clone());
        } else {
            p.message = Some(
                if kind == FindOpen::Missing {
                    crate::tr("Других открытых замечаний без связи нет")
                } else {
                    crate::tr("Других открытых замечаний с доступной позицией нет")
                }
                .into(),
            );
        }
    }
    fn active_note(&self) -> Option<(&State, &Note)> {
        let s = self.state.as_deref()?;
        let rows = notes(s);
        let n = &rows[self.review_panel.as_ref()?.index(s)?];
        Some((s, n))
    }
    fn review_ready(&self, s: &State) -> bool {
        let t = &s.snap.session.transport;
        self.can_import()
            && t.stopped
            && !t.adjusting
            && !self.failed
            && !self.offline
            && !self.closing
            && self.seeking.is_none()
            && self.fader_pass().is_none()
            && s.pending_fader.is_none()
    }
    fn jump_error(&self, s: &State, loc: Location<'_>) -> Option<&'static str> {
        loc.jump_error(s.snap.session.end, |id| !self.views.tracks.hidden(id))
            .or_else(|| {
                (!self.review_ready(s)).then_some(crate::tr(
                    "Для перехода остановите транспорт и завершите редактирование",
                ))
            })
    }
    fn resolve_note(&mut self, id: &str, resolved: bool) {
        if let Some((s, n)) = self.active_note()
            && n.id == id
            && n.resolved != resolved
            && self.review_ready(s)
        {
            let change = json!({"id":n.id,"resolved":resolved,"token":s.note_token()});
            if let Some(p) = self.review_panel.as_mut() {
                p.message = None;
            }
            self.send(Action::Review(change));
        }
    }
    fn note_range(&self, s: &State) -> Option<Target> {
        if self.edit.spans().len() > 1 {
            return None;
        }
        let (a, b) = self.edit.selection.timeline.or(self.edit.range)?;
        if a < 0 || b <= a || b > s.snap.session.end {
            return None;
        }
        let tracks = self.marked_lanes();
        let track = if tracks.len() == 1
            && s.snap
                .session
                .tracks
                .iter()
                .any(|r| r.audio && r.id == tracks[0])
        {
            Some(tracks[0].clone())
        } else {
            None
        };
        Some(Target::Audio {
            start: a as u64,
            end: b as u64,
            track,
        })
    }
    fn note_take(&self, s: &State) -> Option<Target> {
        let ids = self.edit.objects();
        let [id] = ids.as_slice() else { return None };
        Some(Target::Take {
            mark: s.take_mark(id, None)?,
        })
    }
    fn write_take_note(&mut self) {
        if let Some(s) = self.state.as_deref()
            && self.review_ready(s)
            && let Some(t) = self.note_take(s)
        {
            self.write_target(t);
        }
    }
    fn note_cue(&self, s: &State) -> Option<Target> {
        if self.seeking.is_some() {
            return None;
        }
        let c = s.cues.as_ref()?;
        let i = if let Some(i) = c.selected {
            i
        } else {
            let t = s.snap.session.transport.sample;
            let mut active = c
                .window(t, t.saturating_add(1))
                .filter(|&i| c.bounds(i).1 > t);
            let i = active.next()?;
            if active.next().is_some() {
                return None;
            }
            i
        };
        Some(Target::Cue { mark: c.mark(i)? })
    }
    fn write_cue_note(&mut self) {
        if let Some(s) = self.state.as_deref()
            && self.review_ready(s)
            && let Some(t) = self.note_cue(s)
        {
            self.write_target(t);
        }
    }
    fn write_note(&mut self, audio: bool) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        if !self.review_ready(s) {
            return;
        }
        let target = if audio {
            let Some(t) = self.note_range(s) else { return };
            t
        } else {
            Target::Text {}
        };
        self.write_target(target);
    }
    fn write_target(&mut self, target: Target) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(token) = s.note_token() else { return };
        let heading = caption(s, &target);
        self.cue_text = Some(cue_text::Dialog::note(token, target, heading));
        self.close_notes();
    }
    fn jump_note(&mut self) {
        let Some((s, n)) = self.active_note() else {
            return;
        };
        let Ok(loc) = s.note_location(n) else { return };
        if self.jump_error(s, loc).is_some() {
            return;
        }
        let (at, selected) = match loc {
            Location::Text => return,
            Location::Cue { index, .. } => {
                self.close_notes();
                self.send(Action::Cue(index));
                return;
            }
            Location::Frame(mark, pos) => {
                let still = still::Still::new(mark.clone(), true);
                if let Some(panel) = self.review_panel.as_mut() {
                    panel.picture = Some(still)
                }
                self.reset_modal();
                self.send(Action::Seek(pos.start as i64));
                return;
            }
            Location::Take(r, [start, _]) => {
                let id = r.id.clone();
                (start, self.select_objects(vec![id]))
            }
            Location::Audio { start, end, track } => {
                let selection = if let Some(id) = track {
                    self.workspace(
                        "workspace.select_ranges",
                        json!({"tracks":[id],"ranges":[[start,end]]}),
                    )
                } else {
                    self.workspace("workspace.time_selection", json!({"start":start,"end":end}))
                };
                (start, selection.map(|_| ()))
            }
        };
        if let Err(message) = selected {
            if let Some(p) = self.review_panel.as_mut() {
                p.message = Some(message);
            }
            return;
        }
        self.close_notes();
        if !matches!(self.views.current.page, Page::Editor | Page::Split) {
            self.show(Page::Editor)
        }
        let at = at as i64;
        if let Some(scale) = self.last_timeline
            && !(scale.start..scale.start + scale.span).contains(&at)
        {
            self.camera.scroll((at - scale.span / 8).max(0));
        }
        self.send(Action::Seek(at))
    }
    fn copy_frame_note(&mut self, cx: &mut Context<Self>) {
        let Some((s, note)) = self.active_note() else {
            return;
        };
        let message = match s.copy_frame_note(&note.id) {
            Ok(packet) => {
                cx.write_to_clipboard(ClipboardItem::new_string(packet));
                crate::tr("Замечание скопировано. В другом монтаже нажмите Alt+J, затем Ctrl+V.")
                    .into()
            }
            Err(e) => e.to_string(),
        };
        if let Some(p) = self.review_panel.as_mut() {
            p.message = Some(message);
        }
    }

    fn prepare_note_paste(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        if !self.review_ready(s) || s.film.is_none() {
            return;
        }
        let Some(p) = self.review_panel.as_mut() else {
            return;
        };
        let packet = cx
            .read_from_clipboard()
            .and_then(|i| i.text())
            .unwrap_or_default();
        match s.preview_frame_note(&packet) {
            Ok((note, pos)) => {
                p.message = None;
                p.paste = Some(Paste {
                    id: note.id,
                    text: note.text,
                    frame: pos.frame,
                    change: json!({"packet":packet,"token":s.note_token(),"frame":pos.frame}),
                });
            }
            Err(e) => p.message = Some(e.to_string()),
        }
    }

    fn cancel_note_paste(&mut self) {
        if let Some(p) = self.review_panel.as_mut() {
            p.paste = None;
        }
    }

    fn accept_note_paste(&mut self) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        if !self.review_ready(s) {
            return;
        }
        let Some(p) = self.review_panel.as_mut() else {
            return;
        };
        let Some(draft) = p.paste.as_ref() else {
            return;
        };
        if s.note_token().is_some_and(|t| draft.change["token"] == t)
            && let Some(draft) = p.paste.take()
        {
            p.select(draft.id);
            self.send(Action::Review(draft.change));
        }
    }

    pub(super) fn note_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.review_panel.as_mut() else {
            return false;
        };
        p.message = None;
        if p.paste.is_some() {
            match k.key.as_str() {
                "escape" => self.cancel_note_paste(),
                "enter" | "return" => self.accept_note_paste(),
                _ => {}
            }
            return true;
        }
        if p.picture.is_some() {
            match k.key.as_str() {
                "escape" => self.back_to_notes(),
                "enter" | "return" => self.describe_still(),
                "delete" | "backspace" => self.clear_still(),
                _ => {}
            }
            return true;
        }
        match k.key.as_str() {
            "escape" => self.close_notes(),
            "c" | "с" if k.modifiers.control => self.copy_frame_note(cx),
            "v" | "м" if k.modifiers.control => self.prepare_note_paste(cx),
            "f" | "а" if !k.modifiers.control && !k.modifiers.alt => self.open_still(),
            "o" | "щ" if !k.modifiers.control && !k.modifiers.alt => {
                let open_only = !p.open_only;
                self.filter_notes(open_only)
            }
            "b" | "и" if !k.modifiers.control && !k.modifiers.alt => {
                self.find_open_note(FindOpen::Missing)
            }
            "up" if k.modifiers.control => self.find_open_note(FindOpen::Previous),
            "down" if k.modifiers.control => self.find_open_note(FindOpen::Next),
            "up" => self.step_review_note(-1),
            "down" => self.step_review_note(1),
            "pageup" => self.step_review_note(-(PAGE as isize)),
            "pagedown" => self.step_review_note(PAGE as isize),
            "return" | "enter" => self.jump_note(),
            "t" | "е" if !k.modifiers.control && !k.modifiers.alt => self.write_take_note(),
            "c" | "с" if !k.modifiers.control && !k.modifiers.alt => self.write_cue_note(),
            "n" | "т" if !k.modifiers.control && !k.modifiers.alt => self.write_note(false),
            "r" | "к" if !k.modifiers.control && !k.modifiers.alt => self.write_note(true),
            _ => {}
        }
        true
    }
}
