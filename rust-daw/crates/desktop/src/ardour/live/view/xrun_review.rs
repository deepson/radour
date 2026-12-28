// SPDX-License-Identifier: GPL-3.0-or-later
//! Consult source marks; an engine counter also includes non-recording events.
use super::*;

fn buffer_hint(block: u32, recorded: bool) -> String {
    let mut hint = if block > 0 {
        crate::i18n::message(
            "Текущий буфер JACK — {block} отсч.",
            &[format_args!("{block}")],
        )
    } else {
        crate::tr("Текущий размер буфера JACK неизвестен.").into()
    };
    if recorded {
        hint.push_str(crate::tr(
            "\nПропуски возможны и без плагинов. Проверьте запись у отметок.",
        ));
        if (1..256).contains(&block) {
            let next = if block < 128 { 128 } else { 256 };
            hint.push_str(&crate::i18n::message("\nСначала остановите запись и транспорт. Затем попробуйте\nбуфер JACK {next} отсч. и сделайте пробный дубль.", &[format_args!("{next}")]));
        }
    }
    hint
}

fn nearest(
    candidates: impl Iterator<Item = (i64, usize)>,
    here: i64,
    forward: bool,
) -> Option<(i64, Vec<usize>)> {
    let mut best = None;
    let mut rows = Vec::new();
    for (frame, row) in candidates {
        let rank = if forward {
            (frame <= here, frame)
        } else {
            (frame >= here, !frame)
        };
        if best.is_none_or(|(previous, _)| rank < previous) {
            best = Some((rank, frame));
            rows.clear();
        }
        if best.is_some_and(|(_, nearest)| nearest == frame) {
            rows.push(row);
        }
    }
    best.map(|(_, frame)| (frame, rows))
}

impl Live {
    pub(super) fn select_xrun(&mut self, forward: bool) -> Result<i64, String> {
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        if self.arming || s.punch.is_some() || self.fader_pass().is_some() {
            return Err(crate::tr("Сначала завершите запись").into());
        }
        let visible: HashSet<_> = self.audio_ids().into_iter().collect();
        let here = s.snap.session.transport.sample;
        let points = s.region_index.marked().iter().filter_map(|&(track, i)| {
            if !visible.contains(&s.model.tracks[track].id) {
                return None;
            }
            let r = &s.model.regions[i];
            let h = s.shapes.get(&r.id)?;
            let marks = s.model.capture_marks(&h.sources);
            let frame = marks.jump(
                r.offset as i64,
                r.frames as i64,
                s.model.start(r) as i64,
                here,
                forward,
            )?;
            Some((frame, i))
        });
        let (frame, rows) = nearest(points, here, forward).ok_or(crate::tr(
            "На видимых аудиодорожках нет сохранённых отметок XRUN",
        ))?;
        if rows.len() > 256 {
            return Err(crate::tr(
                "В этом месте больше 256 регионов с XRUN. Скройте часть дорожек",
            )
            .into());
        }
        let ids = rows
            .iter()
            .map(|&i| s.model.regions[i].id.clone())
            .collect();
        self.select_objects(ids)?;
        if !matches!(self.views.current.page, Page::Editor | Page::Split) {
            self.show(Page::Editor);
        }
        self.reveal_lane.set(Some(self.selected.clone()));
        if let Some(scale) = self.last_timeline
            && !(scale.start..scale.start.saturating_add(scale.span)).contains(&frame)
        {
            self.camera.scroll((frame - scale.span / 8).max(0));
        }
        self.status = crate::i18n::message(
            "XRUN  ·  отсчёт {frame}  ·  затронуто регионов {}",
            &[format_args!("{frame}"), format_args!("{}", rows.len())],
        );
        Ok(frame)
    }

    pub(super) fn xrun_readout(
        &self,
        cx: &Context<Self>,
        s: &State,
        compact: bool,
    ) -> Stateful<Div> {
        let count = s.region_index.marked().len();
        let c = self.colors();
        let text = if compact {
            format!("XRUN  {}", self.xruns)
        } else {
            crate::i18n::message(
                "XRUN  {}    Запись  {}   ",
                &[
                    format_args!("{}", self.xruns),
                    format_args!("{}", self.recorded),
                ],
            )
        };
        let ink = match (compact, self.recorded > 0 || count > 0, self.xruns > 0) {
            (true, false, false) => c.sub,
            (true, ..) => c.alert(),
            (false, true, _) => RED,
            (false, false, true) => GOLD,
            _ => INK,
        };
        let hint: SharedString = crate::i18n::message("XRUN движка {}  ·  при записи {}  ·  с отметками в проекте {}\nЩелчок — следующий пропуск на видимых дорожках. Shift — предыдущий.\n{}", &[format_args!("{}",self.xruns),format_args!("{}",self.recorded),format_args!("{}",count),format_args!("{}",buffer_hint(s.snap.session.block_size,self.recorded > 0))]).into();
        label(text, ink)
            .id(if compact { "xrun-bottom" } else { "xrun-top" })
            .tooltip(move |_, app| app.new(|_| icons::Hint(hint.clone())).into())
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if v.waiting || v.closing || v.failed || v.offline {
                        return;
                    }
                    match v.select_xrun(!e.modifiers.shift) {
                        Ok(frame) => v.send(Action::Seek(frame)),
                        Err(reason) => v.status = reason,
                    }
                    cx.notify();
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{buffer_hint, nearest};
    #[test]
    fn offer_a_longer_buffer_only_after_capture_xruns_at_short_periods() {
        let short = buffer_hint(64, true);
        assert!(short.contains("64 отсч.") && short.contains("128 отсч."));
        assert!(short.contains("остановите") && short.contains("без плагинов"));
        assert!(buffer_hint(128, true).contains("256 отсч."));
        assert!(!buffer_hint(64, false).contains("128 отсч."));
        assert!(!buffer_hint(256, true).contains("попробуйте"));
        assert!(!buffer_hint(0, true).contains("0 отсч."));
    }

    #[test]
    fn walks_the_project_in_both_directions_and_keeps_simultaneous_lanes() {
        let hits = [(30, 2), (60, 3), (10, 4), (30, 5)];
        let find = |here, forward| nearest(hits.into_iter(), here, forward).unwrap();
        assert_eq!(find(29, true), (30, vec![2, 5]));
        assert_eq!(find(31, false), (30, vec![2, 5]));
        assert_eq!(find(30, true), (60, vec![3]));
        assert_eq!(find(30, false), (10, vec![4]));
        assert_eq!(find(60, true), (10, vec![4]));
        assert_eq!(find(10, false), (60, vec![3]));
        assert_eq!(nearest([(0, 3)].into_iter(), 0, false), Some((0, vec![3])));
        assert!(nearest([].into_iter(), 0, true).is_none());
    }
}
