// SPDX-License-Identifier: GPL-3.0-or-later
//! One embedded cue. The draft stays local until Apply. The session owner
//! checks the activation, version, filter and row again before replacing.
use super::super::cues::{Change, EditSnapshot, Sheet};
use super::*;
use daw_lab_core::review::notes::Target;
use std::{cell::RefCell, ops::Range, rc::Rc};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

// A hit may still be relative to the layout before a paste. Edits can also
// join clusters across the cut. Use full context without walking every
// preceding grapheme on each keystroke at the end of a long line.
fn caret_boundary(value: &str, position: usize) -> usize {
    let pos = value.floor_char_boundary(position.min(value.len()));
    let mut cursor = GraphemeCursor::new(pos, value.len(), true);
    if cursor.is_boundary(value, 0) == Ok(true) {
        pos
    } else {
        cursor
            .next_boundary(value, 0)
            .ok()
            .flatten()
            .unwrap_or(value.len())
    }
}

#[derive(Clone)]
struct Text {
    value: Arc<str>,
    start: usize,
    end: usize,
}
impl Text {
    fn new(value: &str) -> Self {
        Self {
            value: value.into(),
            start: 0,
            end: value.len(),
        }
    }
    fn range(&self) -> Range<usize> {
        self.start.min(self.end)..self.start.max(self.end)
    }
    fn select(&mut self, to: usize, extend: bool) {
        let to = caret_boundary(&self.value, to);
        self.end = to;
        if !extend {
            self.start = to;
        }
    }
    fn select_word(&mut self, hit: usize) {
        let at = caret_boundary(&self.value, hit);
        if let Some((start, word)) = self
            .value
            .split_word_bound_indices()
            .find(|(i, w)| *i + w.len() > at)
        {
            let end = start + word.len();
            if caret_boundary(&self.value, start) == start
                && caret_boundary(&self.value, end) == end
            {
                self.start = start;
                self.end = end;
                return;
            }
        }
        // Word and grapheme boundaries can disagree. Only take the clicked
        // cluster in that case. A hit past the last cluster clears selection.
        self.select(at, false);
        self.move_to("right", false, true);
    }
    fn move_to(&mut self, key: &str, ctrl: bool, extend: bool) {
        let pos = self.end;
        let s = &self.value;
        let left = &s[..pos];
        let right = &s[pos..];
        let to = match key {
            "home" if ctrl => 0,
            "end" if ctrl => s.len(),
            "home" => left.rfind('\n').map_or(0, |i| i + 1),
            "end" => pos + right.find('\n').unwrap_or(right.len()),
            "left" if !extend && self.start != pos => self.range().start,
            "right" if !extend && self.start != pos => self.range().end,
            "left" if ctrl => left
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(i, _)| i),
            "right" if ctrl => {
                pos + right
                    .unicode_word_indices()
                    .find(|(i, _)| *i > 0)
                    .map_or(right.len(), |(i, _)| i)
            }
            "left" => left
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i),
            "right" => pos + right.graphemes(true).next().map_or(0, str::len),
            _ => return,
        };
        self.select(to, extend);
    }
}
const MAX_TEXT_BYTES: usize = 256 * 1024;
const HISTORY_LIMIT: usize = 32;
const INVALID_INSERT: &str = "Слишком длинная реплика или служебный символ";

struct Editor {
    text: Text,
    undo: Vec<Text>,
    redo: Vec<Text>,
}
impl Editor {
    fn new(value: &str) -> Self {
        Self {
            text: Text::new(value),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
    fn history(&mut self, forward: bool) {
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(previous) = from.pop() {
            to.push(std::mem::replace(&mut self.text, previous));
        }
    }
    fn paste<'a>(
        &mut self,
        parts: impl Iterator<Item = &'a str> + Clone,
    ) -> Result<(), &'static str> {
        let retained = self.text.value.len() - self.text.range().len();
        let limit = MAX_TEXT_BYTES.saturating_sub(retained);
        // Only CRLF can shrink. Check borrowed entries before assembling
        // text and handle even a CRLF split between clipboard entries.
        let raw_len: usize = parts.clone().map(str::len).sum();
        if raw_len > 2 * limit {
            return Err(INVALID_INSERT);
        }
        let mut text = String::with_capacity(raw_len.min(limit));
        let mut chars = parts.flat_map(str::chars).peekable();
        while let Some(mut c) = chars.next() {
            if c == '\r' {
                chars.next_if_eq(&'\n');
                c = '\n';
            }
            if c.len_utf8() > limit - text.len() {
                return Err(INVALID_INSERT);
            }
            text.push(c);
        }
        if text.is_empty() {
            return Ok(());
        }
        self.replace(&text, None)
    }
    fn replace(&mut self, insert: &str, delete: Option<(&str, bool)>) -> Result<(), &'static str> {
        let mut next = self.text.clone();
        if let Some((dir, ctrl)) = delete
            && next.range().is_empty()
        {
            next.move_to(dir, ctrl, true);
        }
        let range = next.range();
        if insert == &next.value[range.clone()] {
            // Retyping selected text is still a completed insertion. Leaving
            // it selected would let the next keystroke erase it.
            self.text.select(range.end, false);
            return Ok(());
        }
        let retained = next.value.len() - range.len();
        if insert.len() > MAX_TEXT_BYTES.saturating_sub(retained)
            || insert.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(INVALID_INSERT);
        }
        let mut value = String::with_capacity(retained + insert.len());
        value.push_str(&next.value[..range.start]);
        value.push_str(insert);
        let pos = value.len();
        value.push_str(&next.value[range.end..]);
        next.value = value.into();
        next.select(pos, false);
        self.redo.clear();
        if self.undo.len() == HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(std::mem::replace(&mut self.text, next));
        Ok(())
    }
}

// A successful text replacement retains the exact filtered ordinals.
// Reimporting or switching scopes allocates a new set, even when the new
// row happens to have the requested wording at the same displayed index.
// The engine assigns a fresh cue edit revision + 1. Undo and Redo
// restore an older cue version, even if they restore matching text.
enum PendingEdit {
    Note,
    Cue {
        ids: std::sync::Weak<[usize]>,
        instance: String,
        revision: u64,
    },
}
impl PendingEdit {
    fn cue(ids: &Arc<[usize]>, instance: &str, revision: u64) -> Self {
        Self::Cue {
            ids: Arc::downgrade(ids),
            instance: instance.to_owned(),
            revision,
        }
    }

    fn confirms_cue(&self, current: &Arc<[usize]>, session: &str, saved: u64) -> bool {
        matches!(self, Self::Cue { ids, instance, revision }
            if saved > *revision && instance == session && ids.ptr_eq(&Arc::downgrade(current)))
    }
}

const LINE: f32 = 21.;
const ROWS: usize = 6;
struct Layout {
    origin: Point<Pixels>,
    lines: Vec<WrappedLine>,
    top: Pixels,
    caret: Point<Pixels>,
}
impl Layout {
    fn hit(&self, p: Point<Pixels>) -> usize {
        let line_h = px(LINE);
        let mut y = self.origin.y;
        let mut offset = 0;
        for l in &self.lines {
            let h = l.size(line_h).height;
            if p.y < y + h {
                let relative = point((p.x - self.origin.x).max(px(0.)), (p.y - y).max(px(0.)));
                let i = l
                    .closest_index_for_position(relative, line_h)
                    .unwrap_or_else(|i| i);
                let idx = l
                    .text
                    .grapheme_indices(true)
                    .find(|(n, _)| *n >= i)
                    .map_or(l.len(), |(n, _)| n);
                return offset + idx;
            }
            offset += l.len() + 1;
            y += h;
        }
        offset.saturating_sub(1)
    }
    fn draw(
        &mut self,
        bounds: Bounds<Pixels>,
        text: &Text,
        colors: (u32, Rgba, u32),
        w: &mut Window,
        cx: &mut App,
    ) {
        let line_h = px(LINE);
        let mut run = w.text_style().to_run(text.value.len());
        run.color = rgb(colors.0).into();
        let Ok(lines) = w.text_system().shape_text(
            text.value.to_string().into(),
            px(15.),
            &[run],
            Some(bounds.size.width - px(3.)),
            None,
        ) else {
            return;
        };
        self.lines = lines.into_vec();
        let mut pos = 0;
        let mut y = px(0.);
        let mut caret = point(px(0.), px(0.));
        for l in &self.lines {
            if (pos..=pos + l.len()).contains(&text.end) {
                caret = point(px(0.), y)
                    + l.position_for_index(text.end - pos, line_h)
                        .unwrap_or_default();
            }
            y += l.size(line_h).height;
            pos += l.len() + 1;
        }
        self.top = self
            .top
            .min(caret.y)
            .max(caret.y + line_h - bounds.size.height)
            .min((y - bounds.size.height).max(px(0.)));
        self.origin = bounds.origin - point(px(0.), self.top);
        self.caret = self.origin + caret;
        let mut y = self.origin.y;
        let mut start = 0;
        let range = text.range();
        for l in &self.lines {
            let h = l.size(line_h).height;
            let end = start + l.len();
            if y + h > bounds.top() && y < bounds.bottom() {
                let at = point(bounds.left(), y);
                if !range.is_empty() && range.end > start && range.start <= end {
                    let p = at
                        + l.position_for_index(range.start.saturating_sub(start), line_h)
                            .unwrap_or_default();
                    let q = at
                        + l.position_for_index((range.end - start).min(l.len()), line_h)
                            .unwrap_or_default();
                    let mut row_y = p.y;
                    while row_y <= q.y {
                        let x = if row_y == p.y { p.x } else { bounds.left() };
                        let last = if row_y == q.y {
                            q.x + if range.end > end { px(5.) } else { px(0.) }
                        } else {
                            bounds.right()
                        };
                        if last > x {
                            w.paint_quad(fill(
                                Bounds::new(point(x, row_y), size(last - x, line_h)),
                                colors.1,
                            ));
                        }
                        row_y += line_h;
                    }
                }
                let _ = l.paint(at, line_h, TextAlign::Left, None, w, cx);
            }
            y += h;
            start = end + 1;
        }
        w.paint_quad(fill(
            Bounds::new(self.caret, size(px(1.5), line_h)),
            rgb(colors.2),
        ));
    }
}

pub(super) struct Dialog {
    index: usize,
    source: Option<EditSnapshot>,
    note: Option<Target>,
    token: String,
    original: Arc<str>,
    heading: String,
    draft: Editor,
    layout: Rc<RefCell<Layout>>,
    pending: Option<PendingEdit>,
    notice: String,
}
impl Dialog {
    pub(super) fn new(s: &State, c: &Sheet, index: usize) -> Option<Self> {
        let token = c.token(index, &s.snap.version.instance, s.snap.session.cue_version)?;
        let (a, b, _) = c.bounds(index);
        let rate = s.snap.session.rate;
        let row = c.row(index);
        let heading = format!(
            "№ {}    {} — {}    {}",
            index + 1,
            clock(a.max(0) as u64, rate),
            clock(b.max(0) as u64, rate),
            row.actor
        );
        let mut dialog = Self::draft(index, None, token, heading, &row.text);
        dialog.source =
            c.edit_snapshot(index, &s.snap.version.instance, s.snap.session.cue_version);
        Some(dialog)
    }
    pub(super) fn note(token: String, target: Target, heading: String) -> Self {
        Self::draft(0, Some(target), token, heading, "")
    }
    fn draft(
        index: usize,
        note: Option<Target>,
        token: String,
        heading: String,
        value: &str,
    ) -> Self {
        let draft = Editor::new(value);
        Self {
            index,
            source: None,
            note,
            token,
            original: draft.text.value.clone(),
            draft,
            heading,
            layout: Rc::new(RefCell::new(Layout {
                origin: Point::default(),
                caret: Point::default(),
                top: px(0.),
                lines: Vec::new(),
            })),
            pending: None,
            notice: String::new(),
        }
    }
    pub(super) fn status(&self) -> Value {
        json!({"index":self.note.is_none().then_some(self.index),"review":self.note.is_some(),"pending":self.pending.is_some(),"modified":self.original!=self.draft.text.value,
          "characters":self.draft.text.value.chars().count(),"selection":self.draft.text.value[self.draft.text.range()].chars().count(),
          "lines":self.draft.text.value.split('\n').count(),"warning":!self.notice.is_empty()})
    }
    fn fresh(&self, s: &State) -> bool {
        if let Some(target) = &self.note {
            return s.note_token().as_ref() == Some(&self.token)
                && match target {
                    Target::Take { mark } => s.take_position(mark).is_some(),
                    Target::Cue { mark } => s
                        .cues
                        .as_ref()
                        .and_then(|c| c.marked(mark))
                        .is_some_and(|(_, changed)| !changed),
                    Target::Frame { mark } => s.frame_mark(mark.area).as_ref() == Some(mark),
                    _ => true,
                };
        }
        s.cues
            .as_ref()
            .and_then(|c| {
                c.token(
                    self.index,
                    &s.snap.version.instance,
                    s.snap.session.cue_version,
                )
            })
            .as_ref()
            == Some(&self.token)
    }
    fn valid(&self) -> bool {
        let s = &self.draft.text.value;
        !s.is_empty()
            && s.trim() == s.as_ref()
            && s != &self.original
            && (self.note.is_none() || s.chars().count() <= 768)
    }
    pub(super) fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let layout = self.layout.clone();
        let text = self.draft.text.clone();
        let colors = (
            surface(INK),
            dialog_style::selected(0x346490),
            surface(GREEN),
        );
        let body = div()
            .w_full()
            .h(px(ROWS as f32 * LINE + 14.))
            .p(px(6.))
            .cursor_text()
            .overflow_hidden()
            .bg(dialog_style::entry(BLACK))
            .border_1()
            .border_color(dialog_style::edge(0x465059))
            .rounded(px(4.))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, cx| layout.borrow_mut().draw(bounds, &text, colors, w, cx),
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    if let Some(d) = v.cue_text.as_mut()
                        && d.pending.is_none()
                    {
                        let pos = d
                            .layout
                            .borrow()
                            .hit(e.position)
                            .min(d.draft.text.value.len());
                        let t = &mut d.draft.text;
                        if e.click_count >= 3 {
                            t.start = 0;
                            t.end = t.value.len();
                        } else if e.click_count == 2 {
                            t.select_word(pos);
                        } else {
                            t.select(pos, e.modifiers.shift);
                        }
                        cx.notify()
                    }
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && let Some(d) = v.cue_text.as_mut()
                    && d.pending.is_none()
                {
                    let pos = d
                        .layout
                        .borrow()
                        .hit(e.position)
                        .min(d.draft.text.value.len());
                    if pos != d.draft.text.end {
                        d.draft.text.select(pos, true);
                        cx.notify()
                    }
                }
            }));
        let fresh = self.source.as_ref().is_some_and(|source| {
            s.cues.as_ref().is_some_and(|c| {
                source.unchanged(
                    c,
                    self.index,
                    &s.snap.version.instance,
                    s.snap.session.cue_version,
                )
            })
        }) || self.fresh(s);
        let hint = if self.pending.is_some() {
            crate::tr("Сохраняю реплику…")
        } else if !fresh {
            crate::tr("Данные изменились. Скопируйте правки и откройте окно заново.")
        } else if !self.notice.is_empty() {
            &self.notice
        } else if !s.snap.session.transport.stopped {
            crate::tr("Сначала остановите воспроизведение")
        } else if self.note.is_some() && self.draft.text.value.chars().count() > 768 {
            crate::tr("Сократите замечание до 768 символов")
        } else if self.original != self.draft.text.value && !self.valid() {
            crate::tr("Введите текст без пробелов по краям")
        } else {
            ""
        };
        let panel=stack().relative().left(v.modal_shift.x).top(v.modal_shift.y)
            .child(v.dialog_title(cx,if self.note.is_some(){crate::tr("Добавить замечание")}else{crate::tr("Текст реплики")},Live::cancel_cue_text))
            .p_2().gap_1().w(px(530.)).max_w_full().rounded(px(7.)).shadow_lg()
            .bg(dialog_style::raised(BAR)).border_1().border_color(dialog_style::edge(BLACK))
            .child(label(self.heading.clone(),INK).truncate())
            .child(body)
            .child(label(if hint.is_empty() {crate::tr("Enter  ·  Применить      Shift+Enter  ·  Новая строка      Esc  ·  Отменить")}else{hint}.to_owned(),if hint.is_empty(){MUTED}else{GOLD}).text_size(px(11.)).truncate())
            .child(pack().justify_end()
                .child(tool(cx,"cue-text-cancel",crate::tr("Отмена"),false,|v,_,_|v.cancel_cue_text()))
                .child(tool(cx,"cue-text-accept",crate::tr("Применить"),self.valid() && fresh && self.pending.is_none() && s.snap.session.transport.stopped,|v,_,_|v.apply_cue_text())));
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
    fn cancel_cue_text(&mut self) {
        if self.cue_text.as_ref().is_some_and(|d| d.pending.is_none()) {
            let review = self.cue_text.take().is_some_and(|d| d.note.is_some());
            if review {
                self.review_panel = self.state.as_deref().map(review_panel::Panel::new)
            }
            self.reset_modal();
        }
    }
    fn apply_cue_text(&mut self) {
        let Some(d) = self.cue_text.as_ref() else {
            return;
        };
        let Some(s) = self.state.as_ref() else { return };
        if d.pending.is_some()
            || !d.valid()
            || !self.can_import()
            || !s.snap.session.transport.stopped
            || !d.fresh(s)
        {
            return;
        }
        let (action, pending) = if let Some(target) = &d.note {
            let mut change = match target {
                Target::Text {} => json!({"start":0,"end":0,"track":"project"}),
                Target::Audio { start, end, track } => {
                    json!({"start":start,"end":end,"track":track.as_deref().unwrap_or("project")})
                }
                Target::Take { mark } => {
                    let Some((r, [start, end])) =
                        self.state.as_deref().and_then(|s| s.take_position(mark))
                    else {
                        return;
                    };
                    json!({"region":r.id,"start":start,"end":end})
                }
                Target::Cue { mark } => {
                    let Some(c) = s.cues.as_ref() else { return };
                    let Some((index, false)) = c.marked(mark) else {
                        return;
                    };
                    let Some(token) =
                        c.token(index, &s.snap.version.instance, s.snap.session.cue_version)
                    else {
                        return;
                    };
                    json!({"index":index,"cue_token":token})
                }
                Target::Frame { mark } => json!({"frame":mark.original_frame,"area":mark.area}),
            };
            change["token"] = json!(d.token);
            change["text"] = json!(d.draft.text.value.as_ref());
            (Action::Review(change), PendingEdit::Note)
        } else {
            let Some(c) = s.cues.as_ref() else { return };
            let pending =
                PendingEdit::cue(&c.ids, &s.snap.version.instance, s.snap.version.revision);
            (
                Action::Subtitles(Change::Replace {
                    index: d.index,
                    token: d.token.clone(),
                    text: d.draft.text.value.to_string(),
                }),
                pending,
            )
        };
        self.send(action);
        if let Some(d) = self.cue_text.as_mut() {
            d.pending = self.waiting.then_some(pending);
        }
    }
    pub(super) fn finish_cue_text(&mut self, msg: &str) {
        let Some(d) = self.cue_text.as_mut() else {
            return;
        };
        let Some(pending) = d.pending.take() else {
            return;
        };
        if self.state.as_ref().is_some_and(|s| {
            if let Some(target) = &d.note {
                return !d.fresh(s)
                    && s.notes
                        .as_ref()
                        .and_then(|b| b.book.notes().last())
                        .is_some_and(|n| {
                            &n.target == target && n.text == d.draft.text.value.as_ref()
                        });
            }
            s.cues.as_ref().is_some_and(|c| {
                pending.confirms_cue(&c.ids, &s.snap.version.instance, s.snap.session.cue_version)
                    && d.index < c.ids.len()
                    && c.row(d.index).text == d.draft.text.value.as_ref()
            })
        }) {
            self.cancel_cue_text();
        } else {
            d.notice = msg.to_owned();
        }
    }
    pub(super) fn cue_text_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.cue_text.as_mut() else {
            return false;
        };
        if d.pending.is_some() {
            return true;
        }
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let shift = k.modifiers.shift;
        let draft = &mut d.draft;
        let mut insert = None;
        let mut delete = None;
        match key {
            "escape" => {
                self.cancel_cue_text();
                return true;
            }
            "return" | "enter" if !shift => {
                self.apply_cue_text();
                return true;
            }
            "return" | "enter" => insert = Some("\n".to_string()),
            "a" | "ф" if ctrl => {
                draft.text.start = 0;
                draft.text.end = draft.text.value.len();
            }
            "c" | "с" | "x" | "ч" if ctrl => {
                let range = draft.text.range();
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        draft.text.value[range].to_owned(),
                    ));
                    if matches!(key, "x" | "ч") {
                        insert = Some(String::new());
                    }
                }
            }
            "v" | "м" if ctrl => {
                let Some(item) = cx.read_from_clipboard() else {
                    return true;
                };
                let mut parts = item
                    .entries()
                    .iter()
                    .filter_map(|entry| match entry {
                        gpui::ClipboardEntry::String(s) if !s.text.is_empty() => {
                            Some(s.text.as_str())
                        }
                        _ => None,
                    })
                    .peekable();
                let result = if parts.peek().is_some() {
                    draft.paste(parts)
                } else if let Some(paths) = item.text() {
                    // Preserve GPUI's fallback for a file-only clipboard.
                    draft.paste(std::iter::once(paths.as_str()))
                } else {
                    return true;
                };
                d.notice = result.err().unwrap_or_default().into();
            }
            "z" | "я" if ctrl => {
                draft.history(shift);
                d.notice.clear()
            }
            "y" | "н" if ctrl => {
                draft.history(true);
                d.notice.clear()
            }
            "home" | "end" | "left" | "right" => draft.text.move_to(key, ctrl, shift),
            "up" | "down" => {
                let l = d.layout.borrow();
                let to = l.hit(l.caret + point(px(0.), px(if key == "up" { -LINE } else { LINE })));
                draft.text.select(to.min(draft.text.value.len()), shift)
            }
            "delete" | "backspace" => {
                delete = Some((if key == "delete" { "right" } else { "left" }, ctrl));
                insert = Some(String::new());
            }
            _ if !ctrl && !k.modifiers.alt => {
                insert = if key == "space" {
                    Some(" ".into())
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.into()))
                };
            }
            _ => {}
        }
        if let Some(text) = insert {
            d.notice = draft
                .replace(&text, delete)
                .err()
                .unwrap_or_default()
                .into();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Editor;
    #[test]
    fn selection_and_deletion_use_grapheme_boundaries_and_local_history() {
        let mut d = Editor::new("Маяк\nе\u{301}👩‍🔬");
        d.text.move_to("right", false, false);
        d.replace("", Some(("left", false))).unwrap();
        assert_eq!(&*d.text.value, "Маяк\nе\u{301}");
        d.text.move_to("left", false, true);
        d.replace("и", None).unwrap();
        assert_eq!(&*d.text.value, "Маяк\nи");
        d.history(false);
        d.history(false);
        assert_eq!(&*d.text.value, "Маяк\nе\u{301}👩‍🔬");
        d.history(true);
        d.text.move_to("home", false, false);
        d.text.move_to("end", false, true);
        assert_eq!(&d.text.value[d.text.range()], "е\u{301}");
        d.replace("новая", None).unwrap();
        d.history(true);
        assert_eq!(&*d.text.value, "Маяк\nновая");
    }
    #[test]
    fn stale_hit_after_paste_cannot_split_a_utf8_scalar() {
        let mut d = Editor::new("abcdef");
        d.replace("я", None).unwrap();
        d.text.select(1, false);
        d.replace("линия", None).unwrap();
        assert_eq!(&*d.text.value, "линияя");
    }
    #[test]
    fn invalid_paste_keeps_selection_and_history() {
        let mut d = Editor::new("первая");
        assert!(d.replace("bad\0line", None).is_err());
        assert_eq!(d.text.range(), 0.."первая".len());
        assert!(d.undo.is_empty());
    }

    #[test]
    fn retyping_the_selection_advances_the_caret_without_an_undo_step() {
        let mut d = Editor::new("Я");
        d.replace("Я", None).unwrap();
        assert!(d.undo.is_empty());
        d.replace("!", None).unwrap();
        assert_eq!(&*d.text.value, "Я!");
        d.history(false);
        assert_eq!(&*d.text.value, "Я");
        assert_eq!(d.text.range(), 2..2);
        d.history(true);
        assert_eq!(&*d.text.value, "Я!");
    }

    #[test]
    fn a_stale_offset_cannot_delete_part_of_a_cluster() {
        for cluster in ["е\u{301}", "👩‍🔬", "🇷🇺", "✋🏾"] {
            let mut d = Editor::new(&format!("А{cluster}Б"));
            let inside = "А".len() + cluster.chars().next().unwrap().len_utf8();
            d.text.select(inside, false);
            d.replace("", Some(("left", false))).unwrap();
            assert_eq!(&*d.text.value, "АБ");
            d.history(false);
            assert_eq!(&*d.text.value, format!("А{cluster}Б"));
        }
    }

    #[test]
    fn grapheme_after_a_cut_uses_both_sides_of_the_join() {
        let mut d = Editor::new("а\n\u{301}б");
        d.text.select("а".len(), false);
        d.replace("", Some(("right", false))).unwrap();
        assert_eq!(&*d.text.value, "а\u{301}б");
        assert_eq!(d.text.end, "а\u{301}".len());
        d.replace("!", None).unwrap();
        assert_eq!(&*d.text.value, "а\u{301}!б");
        d.history(false);
        d.history(false);
        assert_eq!(&*d.text.value, "а\n\u{301}б");
    }

    #[test]
    fn only_a_new_cue_version_in_the_submitted_scope_can_confirm_the_edit() {
        use super::{Arc, PendingEdit};
        let ids: Arc<[usize]> = Arc::from([3, 5]);
        let edit = PendingEdit::cue(&ids, "A", 10);
        let switched: Arc<[usize]> = Arc::from([7, 9]);
        let restored: Arc<[usize]> = Arc::from([3, 5]);
        assert!(!edit.confirms_cue(&switched, "A", 11));
        assert!(!edit.confirms_cue(&restored, "A", 11));
        assert!(!edit.confirms_cue(&ids, "B", 11));
        assert!(!edit.confirms_cue(&ids, "A", 10));
        assert!(!edit.confirms_cue(&ids, "A", 9));
        assert!(!PendingEdit::Note.confirms_cue(&ids, "A", 11));
        assert!(edit.confirms_cue(&ids.clone(), "A", 11));
    }

    #[test]
    fn paste_limits_normalized_bytes_without_changing_a_rejected_draft() {
        use super::MAX_TEXT_BYTES;
        let mut d = Editor::new("Ёж");
        d.replace("Тест", None).unwrap();
        d.history(false);
        for bad in [
            "я".repeat(MAX_TEXT_BYTES + 1),
            "ё".repeat(MAX_TEXT_BYTES / 2 + 1),
            "а\0б".into(),
        ] {
            assert!(d.paste([bad.as_str()].into_iter()).is_err());
            assert_eq!(&*d.text.value, "Ёж");
            assert_eq!(d.text.range(), 0.."Ёж".len());
            assert!(d.undo.is_empty());
            assert_eq!(d.redo.len(), 1);
        }
        let prefix = "ю".repeat(MAX_TEXT_BYTES / 2 - 2);
        d.paste([prefix.as_str(), "\r", "\nс\r"].into_iter())
            .unwrap();
        assert_eq!(d.text.value.len(), MAX_TEXT_BYTES);
        assert!(d.text.value.ends_with("\nс\n"));
        assert!(d.redo.is_empty());
        assert!(d.paste(["я"].into_iter()).is_err());
        assert_eq!(d.undo.len(), 1);
        d.text.move_to("left", false, true);
        d.paste(["\r\n"].into_iter()).unwrap();
        assert_eq!(d.text.range(), MAX_TEXT_BYTES..MAX_TEXT_BYTES);
        assert_eq!(d.undo.len(), 1);
        d.history(false);
        assert_eq!(&*d.text.value, "Ёж");
    }

    #[test]
    fn long_cue_history_has_one_bound_across_undo_redo_and_branching() {
        use super::{HISTORY_LIMIT, MAX_TEXT_BYTES};
        let prefix = "ф".repeat(MAX_TEXT_BYTES / 2 - 64);
        let mut d = Editor::new(&prefix);
        d.text.move_to("right", false, false);
        for _ in 0..64 {
            d.replace("я", None).unwrap();
        }
        assert_eq!(d.text.value.len(), MAX_TEXT_BYTES);
        assert_eq!(d.undo.len(), HISTORY_LIMIT);
        for _ in 0..HISTORY_LIMIT + 1 {
            d.history(false);
            assert_eq!(d.undo.len() + d.redo.len(), HISTORY_LIMIT);
        }
        assert_eq!(d.text.value.len(), MAX_TEXT_BYTES - HISTORY_LIMIT * 2);
        for _ in 0..HISTORY_LIMIT {
            d.history(true);
        }
        assert_eq!(d.text.value.len(), MAX_TEXT_BYTES);
        d.history(false);
        d.replace("б", None).unwrap();
        assert!(d.redo.is_empty());
        assert_eq!(d.undo.len(), HISTORY_LIMIT);
        assert!(d.text.value.ends_with("яб"));
    }

    #[test]
    fn word_selection_never_cuts_a_flag_or_leaves_an_old_selection_at_eof() {
        let prefix = "🇷\u{fe0f}";
        let mut d = Editor::new(&format!("{prefix}🇺🇸"));
        d.text.select_word(prefix.len());
        assert_eq!(&d.text.value[d.text.range()], "🇺🇸");
        d.replace("!", None).unwrap();
        assert_eq!(&*d.text.value, format!("{prefix}!"));
        let mut d = Editor::new("Раз\nЁж");
        d.text.select_word("Раз\n".len());
        assert_eq!(&d.text.value[d.text.range()], "Ёж");
        d.text.select_word(d.text.value.len());
        d.replace("!", None).unwrap();
        assert_eq!(&*d.text.value, "Раз\nЁж!");
    }
}
