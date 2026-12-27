// SPDX-License-Identifier: GPL-3.0-or-later
//! One local review list for the current snapshot. Selected rows are keyed
//! by ID so an undo or an external status change cannot retarget a click.
use super::*;
use daw_lab_core::review::notes::{Note, Target};

const PAGE: usize = 6;
pub(super) struct Panel {
    id: String,
}
fn notes(s: &State) -> &[Note] {
    s.notes.as_ref().map_or(&[], |d| d.book.notes())
}
fn caption(s: &State, target: &Target) -> String {
    match target {
        Target::Text {} => "Без привязки ко времени".into(),
        Target::Audio { start, end, track } => {
            let lane = track
                .as_ref()
                .map(|id| {
                    s.snap
                        .session
                        .tracks
                        .iter()
                        .find(|r| &r.id == id)
                        .map_or_else(|| "Нет дорожки".to_string(), |r| r.name.clone())
                })
                .unwrap_or_else(|| "Весь проект".into());
            let rate = s.snap.session.rate;
            format!(
                "{lane}   ·   {} — {}   ·   {} отсч.",
                clock(*start, rate),
                clock(*end, rate),
                end - start
            )
        }
    }
}
impl Panel {
    fn index(&self, rows: &[Note]) -> Option<usize> {
        rows.iter().position(|n| n.id == self.id)
    }
    pub(super) fn new(s: &State) -> Self {
        Self {
            id: notes(s).last().map_or_else(String::new, |n| n.id.clone()),
        }
    }
    pub(super) fn status(&self, s: &State) -> Value {
        let rows = notes(s);
        json!({"total":rows.len(),"open":rows.iter().filter(|n|!n.resolved).count(),
            "id":self.index(rows).map(|i|&rows[i].id)})
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let rows = notes(s);
        let selected = self.index(rows);
        let active = selected.map(|i| &rows[i]);
        let first = selected.unwrap_or(0) / PAGE * PAGE;
        let open = rows.iter().filter(|n| !n.resolved).count();
        let mut list = stack()
            .h(px(30. * PAGE as f32))
            .bg(dialog_style::entry(BLACK))
            .rounded(px(4.))
            .overflow_hidden();
        for (i, n) in rows.iter().enumerate().skip(first).take(PAGE) {
            let id = n.id.clone();
            let text = n.text.replace('\n', " ");
            list = list.child(
                pack()
                    .w_full()
                    .h(px(30.))
                    .px_2()
                    .cursor_pointer()
                    .when(selected == Some(i), |row| {
                        row.bg(dialog_style::selected(0x285473))
                    })
                    .child(
                        label(
                            if n.resolved {
                                "Готово"
                            } else {
                                "Открыто"
                            },
                            if n.resolved { MUTED } else { GREEN },
                        )
                        .w(px(69.)),
                    )
                    .child(
                        label(
                            match &n.target {
                                Target::Text {} => "Текст".into(),
                                Target::Audio { start, .. } => clock(*start, n.rate),
                            },
                            if s.note_valid(n) { MUTED } else { GOLD },
                        )
                        .w(px(112.)),
                    )
                    .child(label(text, INK).flex_1().min_w_0().truncate())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                            if let Some(p) = v.review_panel.as_mut() {
                                p.id = id.clone();
                            }
                            if e.click_count == 2 {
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
                .child(label("Замечаний пока нет", INK))
                .child(label(
                    "Выделите фрагмент на дорожке или добавьте текст без привязки.",
                    MUTED,
                ));
        }
        let audio =
            active.is_some_and(|n| s.note_valid(n) && matches!(&n.target, Target::Audio { .. }));
        let hint = active.map_or_else(String::new, |n| {
            if s.note_valid(n) {
                caption(s, &n.target)
            } else {
                "Исходный диапазон недоступен".into()
            }
        });
        let can_edit = v.can_import() && s.snap.session.transport.stopped;
        let can_range = can_edit && v.note_range(s).is_some();
        let next = first + PAGE < rows.len();
        let panel=stack().relative().left(v.modal_shift.x).top(v.modal_shift.y)
            .child(v.dialog_title(cx,"Замечания",Live::close_notes))
            .p_2().gap_1().w(px(586.)).max_w_full().rounded(px(7.)).shadow_lg()
            .bg(dialog_style::raised(BAR)).border_1().border_color(dialog_style::edge(BLACK))
            .child(pack()
               .child(label(format!("Открыто {open} из {}",rows.len()),INK).flex_1())
               .child(tool(cx,"review-prev","Назад",first>0,|v,_,_|v.step_review_note(-(PAGE as isize))))
               .child(tool(cx,"review-next","Далее",next,|v,_,_|v.step_review_note(PAGE as isize))))
            .child(list)
            .child(label(hint,MUTED).truncate().h(px(20.)))
            .child(div().id("review-detail").h(px(78.)).overflow_y_scroll().p_1().bg(dialog_style::entry(BLACK)).rounded(px(4.))
                .child(label(active.map_or_else(String::new,|n|n.text.clone()),INK).whitespace_normal()))
            .child(pack()
                .child(tool(cx,"review-text","Текст…",can_edit,|v,_,_|v.write_note(false)))
                .child(tool(cx,"review-range","К выделению…",can_range,|v,_,_|v.write_note(true)))
                .child(div().flex_1())
                .child(tool(cx,"review-jump","Перейти",audio,|v,_,_|v.jump_note()))
                .child(tool(cx,"review-status",if active.is_some_and(|n|n.resolved){"Вернуть в работу"}else{"Готово"},can_edit && active.is_some(),|v,_,_|v.resolve_note())))
            .child(label(if !can_edit {"Для правки остановите транспорт"}else if can_range {"R  ·  К выделению     N  ·  Текст     Enter  ·  Перейти     Esc  ·  Закрыть"}else{"N  ·  Текст     Для привязки выделите один диапазон времени"},MUTED).text_size(px(11.)));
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
            self.status = "Замечания недоступны для этой сессии".into();
            return;
        }
        self.reset_modal();
        self.review_panel = self.state.as_deref().map(Panel::new);
    }
    pub(super) fn close_notes(&mut self) {
        self.review_panel = None;
        self.reset_modal();
    }
    fn step_review_note(&mut self, by: isize) {
        let Some(p) = self.review_panel.as_mut() else {
            return;
        };
        let Some(s) = self.state.as_ref() else { return };
        let rows = notes(s);
        if !rows.is_empty() {
            let i = p.index(rows).unwrap_or(0);
            let n = i.saturating_add_signed(by).min(rows.len() - 1);
            if by.unsigned_abs() != PAGE || n / PAGE != i / PAGE {
                p.id = rows[n].id.clone();
            }
        }
    }
    fn active_note(&self) -> Option<(&State, &Note)> {
        let s = self.state.as_deref()?;
        let rows = notes(s);
        let n = &rows[self.review_panel.as_ref()?.index(rows)?];
        Some((s, n))
    }
    fn resolve_note(&mut self) {
        if let Some((s, n)) = self.active_note()
            && self.can_import()
            && s.snap.session.transport.stopped
        {
            let change = json!({"id":n.id,"resolved":!n.resolved,"token":s.note_token()});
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
    fn write_note(&mut self, audio: bool) {
        let Some(s) = self.state.as_deref() else {
            return;
        };
        if !self.can_import() || !s.snap.session.transport.stopped {
            return;
        }
        let target = if audio {
            let Some(t) = self.note_range(s) else { return };
            t
        } else {
            Target::Text {}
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
        if !s.note_valid(n)
            || self.waiting
            || s.punch.is_some()
            || !s.snap.session.transport.stopped
        {
            return;
        }
        let Target::Audio { start, end, track } = &n.target else {
            return;
        };
        let (a, b) = (*start as i64, *end as i64);
        let span = if let Some(id) = track {
            self.workspace(
                "workspace.select_ranges",
                json!({"tracks":[id],"ranges":[[a,b]]}),
            )
        } else {
            self.workspace("workspace.time_selection", json!({"start":a,"end":b}))
        };
        if let Err(e) = span {
            self.status = e;
            return;
        }
        self.close_notes();
        if !matches!(self.views.current.page, Page::Editor | Page::Split) {
            self.show(Page::Editor)
        }
        if let Some(scale) = self.last_timeline
            && !(scale.start..scale.start + scale.span).contains(&a)
        {
            self.camera.scroll((a - scale.span / 8).max(0));
        }
        self.send(Action::Seek(a))
    }
    pub(super) fn note_key(&mut self, k: &Keystroke) -> bool {
        if self.review_panel.is_none() {
            return false;
        }
        match k.key.as_str() {
            "escape" => self.close_notes(),
            "up" => self.step_review_note(-1),
            "down" => self.step_review_note(1),
            "pageup" => self.step_review_note(-(PAGE as isize)),
            "pagedown" => self.step_review_note(PAGE as isize),
            "return" | "enter" => self.jump_note(),
            "n" | "т" if !k.modifiers.control && !k.modifiers.alt => self.write_note(false),
            "r" | "к" if !k.modifiers.control && !k.modifiers.alt => self.write_note(true),
            _ => {}
        }
        true
    }
}
