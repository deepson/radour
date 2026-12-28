// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-01, TIME-08, VIDEO-05. Time-only operations shared by the ruler,
//! subtitle log, shortcut editor and the transport menu.
use super::super::cues::{Segment, Sheet};
use super::*;
pub(super) const TAILS: [u32; 6] = [0, 250, 500, 1000, 2000, 5000];
pub(super) fn initial_tail() -> u32 {
    500
}

impl Live {
    pub(super) fn open_cue_menu(&mut self, i: usize, at: Point<Pixels>) {
        let Some(s) = self.state.as_ref().and_then(|s| s.cues.as_ref()) else {
            return;
        };
        if i >= s.ids.len() || self.gesture.is_some() {
            return;
        }
        self.menu_at = at;
        self.floating = None;
        self.menus.begin(true, at);
        self.menus.cue = Some((s.ids.clone(), i));
        self.menu_sample = None;
        self.menu = Some(19);
    }
    fn target_line(&self) -> Option<(&State, &Sheet, usize)> {
        let s = self.state.as_ref()?;
        let c = s.cues.as_ref()?;
        let i = if let Some((ids, i)) = &self.menus.cue {
            if !Arc::ptr_eq(ids, &c.ids) {
                return None;
            }
            *i
        } else {
            c.target(s.snap.session.transport.sample)?
        };
        Some((s, c, i))
    }
    pub(super) fn cue_enabled(&self, j: usize) -> bool {
        let Some((s, c, i)) = self.target_line() else {
            return false;
        };
        let t = &s.snap.session.transport;
        if s.punch.is_some() || t.fader_pass().is_some() || self.arming {
            return false;
        }
        if j == 8 {
            return t.stopped
                && self.can_import()
                && s.film.is_none()
                && s.pending_fader.is_none()
                && c.editable_source(i).is_some();
        }
        if matches!(j, 3 | 4) {
            return (j != 4 || c.ids.len() <= 128) && self.dialogue_track(c).is_some();
        }
        if j == 0 {
            return c.bounds(i).2 <= s.snap.session.end;
        }
        (j < 5 || t.stopped) && c.span(i, s.snap.session.end, None).is_ok()
    }
    fn dialogue_track(&self, c: &Sheet) -> Option<String> {
        let id = if c.scope.is_empty() {
            &self.selected
        } else {
            &c.scope
        };
        self.audio_ids().into_iter().find(|t| t == id)
    }
    pub(super) fn select_dialogue(&mut self, first: usize, count: usize) -> Result<(), String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        let c = s.cues.as_ref().ok_or(crate::tr("Нет субтитров"))?;
        let end = first
            .checked_add(count)
            .filter(|n| *n <= c.ids.len() && (1..=128).contains(&count))
            .ok_or(crate::tr("Выберите от 1 до 128 реплик"))?;
        let route = self
            .dialogue_track(c)
            .ok_or(crate::tr("Выберите видимую аудиодорожку"))?;
        let spans = (first..end)
            .map(|i| c.span(i, s.snap.session.end, None))
            .collect::<Result<Vec<_>, _>>()?;
        let focus = spans[0].0;
        self.workspace(
            "workspace.select_ranges",
            json!({"tracks":[route],"ranges":spans}),
        )?;
        if !matches!(self.views.current.page, Page::Editor | Page::Split) {
            self.show(Page::Editor)
        }
        if let Some(scale) = self.last_timeline
            && !(scale.start..scale.start + scale.span).contains(&focus)
        {
            self.camera.scroll((focus - scale.span / 8).max(0));
        }
        self.status = crate::i18n::message(
            "Реплик в выделении   ·   {count}",
            &[format_args!("{count}")],
        );
        Ok(())
    }
    pub(super) fn dialogue_action(&mut self, j: usize) {
        let Some((s, c, i)) = self.target_line() else {
            self.status = crate::tr("Список реплик изменился").into();
            return;
        };
        match j {
            0 => self.send(Action::Cue(i)),
            8 => {
                if let Some(editor) = cue_text::Dialog::new(s, c, i) {
                    self.reset_modal();
                    self.cue_text = Some(editor);
                }
            }
            3 | 4 => {
                let (first, count) = if j == 4 { (0, c.ids.len()) } else { (i, 1) };
                if let Err(e) = self.select_dialogue(first, count) {
                    self.status = e
                }
            }
            _ => {
                let action = match j {
                    1 => Segment::Listen,
                    2 => Segment::Context,
                    5 => Segment::Loop,
                    6 => Segment::Punch,
                    _ => return,
                };
                let expected = c.ids.clone();
                if j >= 5 {
                    self.change(|p| p.timing.set("ranges", true))
                }
                self.send(Action::CueSegment(
                    i,
                    action,
                    self.views.current.cue_tail,
                    Some(expected),
                ));
            }
        }
    }
}
