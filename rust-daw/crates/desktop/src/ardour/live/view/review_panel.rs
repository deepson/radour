// SPDX-License-Identifier: GPL-3.0-or-later
//! One local review list for the current snapshot. Selected rows are keyed
//! by ID so an undo or an external status change cannot retarget a click.
use super::*;
mod still;
use daw_lab_core::review::notes::{Note, Target};
use daw_lab_core::review::picture::FULL;

const PAGE: usize = 6;
struct Paste {
    id: String,
    text: String,
    frame: u64,
    change: Value,
}
pub(super) struct Panel {
    id: String,
    paste: Option<Paste>,
    message: Option<String>,
    picture: Option<still::Still>,
}
fn notes(s: &State) -> &[Note] {
    s.notes.as_ref().map_or(&[], |d| d.book.notes())
}
fn caption(s: &State, target: &Target) -> String {
    match target {
        Target::Text {} => "Без привязки ко времени".into(),
        Target::Take { mark } => s
            .take_position(mark)
            .map_or_else(String::new, |(r, [a, b])| {
                let rate = s.snap.session.rate;
                format!(
                    "Дубль  ·  {} – {}  ·  {}",
                    clock(a, rate),
                    clock(b, rate),
                    s.shapes[&r.id].name
                )
            }),
        Target::Cue { mark } => s
            .cues
            .as_ref()
            .and_then(|c| {
                let (idx, changed) = c.marked(mark)?;
                let row = c.row(idx);
                let time = clock(c.bounds(idx).0 as u64, s.snap.session.rate);
                let label = if changed {
                    "Текст изменён"
                } else {
                    "Реплика"
                };
                let excerpt = row
                    .text
                    .chars()
                    .take(80)
                    .collect::<String>()
                    .replace('\n', " ");
                Some(format!("{label}  ·  {time}  {}  {excerpt}", row.actor))
            })
            .unwrap_or_default(),
        Target::Frame { mark } => s.mark_position(mark).map_or_else(
            || "Нет однозначной привязки к исходнику".into(),
            |pos| {
                let area = if mark.area == FULL {
                    "Весь кадр"
                } else {
                    "Область"
                };
                format!(
                    "{area}   ·   кадр {}   ·   {}   ·   источник {}",
                    pos.frame,
                    clock(pos.start, s.snap.session.rate),
                    mark.source
                )
            },
        ),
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
            picture: None,
            paste: None,
            message: None,
            id: notes(s).last().map_or_else(String::new, |n| n.id.clone()),
        }
    }
    pub(super) fn status(&self, s: &State) -> Value {
        let rows = notes(s);
        json!({"total":rows.len(),"open":rows.iter().filter(|n|!n.resolved).count(),
            "paste_frame":self.paste.as_ref().map(|p|p.frame),
            "still":self.picture.as_ref().map(still::Still::status),"id":self.index(rows).map(|i|&rows[i].id)})
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let rows = notes(s);
        if let Some(editor) = &self.picture {
            return editor.draw(v, s, cx);
        }
        if let Some(paste) = &self.paste {
            let ready = v.can_import()
                && s.snap.session.transport.stopped
                && s.note_token().is_some_and(|t| paste.change["token"] == t);
            let panel = stack()
                .relative()
                .left(v.modal_shift.x)
                .top(v.modal_shift.y)
                .child(v.dialog_title(cx, "Замечание из другого монтажа", Live::cancel_note_paste))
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
                    format!("В этом монтаже  ·  кадр {}", paste.frame),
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
                            "Общий ID. Статус и отмена действуют только в этом монтаже."
                        } else {
                            "Остановите транспорт и повторите вставку."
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
                            "Отмена",
                            true,
                            |v, _, _| v.cancel_note_paste(),
                        ))
                        .child(tool(
                            cx,
                            "review-accept-paste",
                            "Добавить",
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
                                Target::Take { .. } => "Дубль".into(),
                                Target::Cue { .. } => "Реплика".into(),
                                Target::Frame { mark } => s.mark_position(mark).map_or_else(
                                    || "Нет кадра".to_string(),
                                    |p| format!("Кадр {}", p.frame),
                                ),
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
        let timed =
            active.is_some_and(|n| s.note_valid(n) && !matches!(&n.target, Target::Text {}));
        let hint = self.message.clone().unwrap_or_else(|| {
            active.map_or_else(String::new, |n| {
                if s.note_valid(n) {
                    caption(s, &n.target)
                } else if matches!(&n.target, Target::Take { .. }) {
                    "Дубль отсутствует, заменён или отмеченный фрагмент обрезан".into()
                } else if matches!(&n.target, Target::Cue { .. }) {
                    "Реплика скрыта фильтром или изменился документ субтитров".into()
                } else if matches!(&n.target, Target::Frame { .. }) {
                    "Кадр отсутствует, повторяется или исходник изменён".into()
                } else {
                    "Исходный диапазон недоступен".into()
                }
            })
        });
        let can_edit = v.can_import() && s.snap.session.transport.stopped;
        let copy = active.is_some_and(|n| {
            !n.resolved && matches!(n.target, Target::Frame { .. }) && s.note_valid(n)
        });
        let can_take = can_edit && v.note_take(s).is_some();
        let can_cue = can_edit && v.note_cue(s).is_some();
        let can_range = can_edit && v.note_range(s).is_some();
        let can_frame = can_edit && v.seeking.is_none() && s.frame_mark(FULL).is_some();
        let next = first + PAGE < rows.len();
        let panel=stack().relative().left(v.modal_shift.x).top(v.modal_shift.y)
            .child(v.dialog_title(cx,"Замечания",Live::close_notes))
            .p_2().gap_1().w(px(586.)).max_w_full().rounded(px(7.)).shadow_lg()
            .bg(dialog_style::raised(BAR)).border_1().border_color(dialog_style::edge(BLACK))
            .child(pack()
               .child(label(format!("Открыто {open} из {}",rows.len()),INK).flex_1())
               .when(s.film.is_some(),|b| b
                    .child(tool(cx,"review-copy-frame","Копировать",copy,|v,_,cx|v.copy_frame_note(cx)))
                    .child(tool(cx,"review-paste-frame","Вставить…",can_edit,|v,_,cx|v.prepare_note_paste(cx))))
               .child(tool(cx,"review-prev","Назад",first>0,|v,_,_|v.step_review_note(-(PAGE as isize))))
               .child(tool(cx,"review-next","Далее",next,|v,_,_|v.step_review_note(PAGE as isize))))
            .child(list)
            .child(label(hint,MUTED).truncate().h(px(20.)))
            .child(div().id("review-detail").h(px(78.)).overflow_y_scroll().p_1().bg(dialog_style::entry(BLACK)).rounded(px(4.))
                .child(label(active.map_or_else(String::new,|n|n.text.clone()),INK).whitespace_normal()))
            .child(pack()
                .child(tool(cx,"review-text","Текст…",can_edit,|v,_,_|v.write_note(false)))
                .when(can_take,|row|row.child(tool(cx,"review-take","К дублю…",true,|v,_,_|v.write_take_note())))
                .when(!can_take || can_range,|row|row.child(tool(cx,"review-range","К выделению…",can_range,|v,_,_|v.write_note(true))))
                .when(s.cues.is_some() && s.film.is_none(), |row| row.child(tool(cx,"review-cue","Реплика…",can_cue,|v,_,_|v.write_cue_note())))
                .child(div().flex_1())
                .when(s.film.is_some(),|row|row.child(tool(cx,"review-frame","Кадр…",can_frame,|v,_,_|v.open_still())))
                .child(tool(cx,"review-jump","Перейти",timed,|v,_,_|v.jump_note()))
                .child(tool(cx,"review-status",if active.is_some_and(|n|n.resolved){"Вернуть в работу"}else{"Готово"},can_edit && active.is_some(),|v,_,_|v.resolve_note())))
            .child(label(if !can_edit {"Для правки остановите транспорт"}else if can_take {"T  ·  К дублю     N  ·  Текст     Enter  ·  Перейти     Esc  ·  Закрыть"}else if can_frame {"F  ·  Кадр     N  ·  Текст     R  ·  К выделению     Enter  ·  Перейти"}else if can_cue {"C  ·  Реплика     R  ·  К выделению     N  ·  Текст     Enter  ·  Перейти"}else if can_range {"R  ·  К выделению     N  ·  Текст     Enter  ·  Перейти     Esc  ·  Закрыть"}else{"N  ·  Текст     Для привязки выделите один диапазон времени"},MUTED).text_size(px(11.)));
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
    fn note_take(&self, s: &State) -> Option<Target> {
        let ids = self.edit.objects();
        let [id] = ids.as_slice() else { return None };
        Some(Target::Take {
            mark: s.take_mark(id, None)?,
        })
    }
    fn write_take_note(&mut self) {
        if self.can_import()
            && let Some(s) = self.state.as_deref()
            && s.snap.session.transport.stopped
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
        if self.can_import()
            && let Some(s) = self.state.as_deref()
            && s.snap.session.transport.stopped
            && let Some(t) = self.note_cue(s)
        {
            self.write_target(t);
        }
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
        if !s.note_valid(n)
            || self.waiting
            || s.punch.is_some()
            || !s.snap.session.transport.stopped
        {
            return;
        }
        if let Target::Take { mark } = &n.target {
            let Some((r, [start, _])) = s.take_position(mark) else {
                return;
            };
            let id = r.id.clone();
            let at = start as i64;
            if let Err(message) = self.select_objects(vec![id]) {
                self.status = message;
                return;
            }
            self.close_notes();
            if !matches!(self.views.current.page, Page::Editor | Page::Split) {
                self.show(Page::Editor)
            }
            if let Some(scale) = self.last_timeline
                && !(scale.start..scale.start + scale.span).contains(&at)
            {
                self.camera.scroll((at - scale.span / 8).max(0));
            }
            self.send(Action::Seek(at));
            return;
        }
        if let Target::Cue { mark } = &n.target {
            if let Some((i, _)) = s.cues.as_ref().and_then(|c| c.marked(mark)) {
                self.close_notes();
                self.send(Action::Cue(i));
            }
            return;
        }
        if let Target::Frame { mark } = &n.target {
            let Some(pos) = s.mark_position(mark) else {
                return;
            };
            let still = still::Still::new(mark.clone(), true);
            if let Some(panel) = self.review_panel.as_mut() {
                panel.picture = Some(still)
            }
            self.reset_modal();
            self.send(Action::Seek(pos.start as i64));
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
    fn copy_frame_note(&mut self, cx: &mut Context<Self>) {
        let Some((s, note)) = self.active_note() else {
            return;
        };
        let message = match s.copy_frame_note(&note.id) {
            Ok(packet) => {
                cx.write_to_clipboard(ClipboardItem::new_string(packet));
                "Замечание скопировано. В другом монтаже нажмите Alt+J, затем Ctrl+V.".into()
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
        if !self.can_import() || !s.snap.session.transport.stopped || s.film.is_none() {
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
        if !self.can_import() {
            return;
        }
        let Some(s) = self.state.as_deref() else {
            return;
        };
        let Some(p) = self.review_panel.as_mut() else {
            return;
        };
        let Some(draft) = p.paste.as_ref() else {
            return;
        };
        if s.snap.session.transport.stopped
            && s.note_token().is_some_and(|t| draft.change["token"] == t)
            && let Some(draft) = p.paste.take()
        {
            p.id = draft.id;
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
        if self
            .review_panel
            .as_ref()
            .is_some_and(|p| p.picture.is_some())
        {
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
