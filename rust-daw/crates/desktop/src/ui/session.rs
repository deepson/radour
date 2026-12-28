//! Shared readout and edits for the desktop project's PCM, instrument and master.
use daw_lab_core::{Cue, Edit, Project, ardour};

/// Guard the UI boundary before allocating a transport or opening a device.
/// A synthesized video preview can have zero samples even for a positive duration.
pub fn initial_frame(p: &Project, samples: usize) -> Result<u64, &'static str> {
    if p.rate == 0 || p.frames == 0 || p.frames != samples as u64 {
        return Err(crate::tr(
            "Для редактора нужен непустой аудиоисточник с корректной частотой",
        ));
    }
    let first = p.cues.first().ok_or(crate::tr("В проекте нет регионов"))?;
    if first.start >= first.end || first.end > p.frames {
        return Err(crate::tr("Первый регион выходит за границы аудиоисточника"));
    }
    Ok(first.start)
}

pub fn timeline_frame(
    x: f32,
    (left, width): (f32, f32),
    origin: f64,
    span: f64,
    frames: u64,
) -> u64 {
    let fraction = ((x - left) / width.max(1.)).clamp(0., 1.);
    (origin + f64::from(fraction) * span).min(frames.saturating_sub(1) as f64) as u64
}

pub fn step(selected: usize, delta: isize, count: usize) -> Option<usize> {
    Some(
        selected
            .saturating_add_signed(delta)
            .min(count.checked_sub(1)?),
    )
}

pub fn fader_db(y: f32, top: f32, height: f32) -> i16 {
    // Match the six-pixel cap at each end of the painted track.
    let t = 1. - (y - top - 6.) / (height - 12.).max(1.);
    ardour::slider_to_db(t.clamp(0., 1.)).round() as i16
}

pub fn level(edit: &Edit, track: usize) -> i16 {
    if track == 2 {
        edit.output_db
    } else {
        edit.pattern.levels[track]
    }
}

pub fn set_level(edit: &mut Edit, track: usize, db: i16) {
    let dst = if track == 2 {
        &mut edit.output_db
    } else {
        &mut edit.pattern.levels[track]
    };
    *dst = db.clamp(-48, 6);
}

pub fn signal(edit: &Edit, i: usize) -> &'static str {
    let p = &edit.pattern;
    if p.muted[i] {
        crate::tr("Молча")
    } else if !p.audible(i) {
        crate::tr("Вне соло")
    } else if i == 1 && p.notes.is_empty() {
        crate::tr("Нет нот")
    } else if p.solo[i] {
        crate::tr("Соло")
    } else {
        crate::tr("В миксе")
    }
}

/// Sorted by start, potentially overlapping. Playback must never change selection.
pub fn playback_cues(cues: &[Cue], frame: u64) -> (String, Option<&Cue>) {
    let end = cues.partition_point(|c| c.start <= frame);
    let mut text = String::new();
    for cue in cues[..end].iter().filter(|c| c.contains(frame)) {
        if !text.is_empty() {
            text.push_str("  /  ");
        }
        text.push_str(&cue.text);
    }
    (text, cues.get(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use daw_lab_core::History;

    #[test]
    fn cursor_in_gap_overlap_and_at_exclusive_end() {
        let cue = |start, end, text: &str| Cue {
            start,
            end,
            text: text.into(),
        };
        let cues = [cue(3, 10, "А"), cue(3, 5, "Б"), cue(12, 14, "В")];
        assert_eq!(playback_cues(&cues, 2), (String::new(), Some(&cues[0])));
        assert_eq!(playback_cues(&cues, 3), ("А  /  Б".into(), Some(&cues[2])));
        assert_eq!(playback_cues(&cues, 5).0, "А");
        assert_eq!(playback_cues(&cues, 10), (String::new(), Some(&cues[2])));
        assert_eq!(playback_cues(&cues, 14), (String::new(), None));
    }

    #[test]
    fn displayed_state_matches_the_pattern() {
        let mut edit = Edit::default();
        assert_eq!(signal(&edit, 1), "Нет нот");
        edit.pattern.toggle(1, 60);
        assert_eq!(signal(&edit, 1), "В миксе");
        edit.pattern.solo[1] = true;
        assert_eq!(signal(&edit, 1), "Соло");
        assert_eq!(signal(&edit, 0), "Вне соло");
        edit.pattern.muted[1] = true;
        assert_eq!(signal(&edit, 1), "Молча");
    }

    #[test]
    fn fader_matches_painted_taper_and_edits_only_one_channel() {
        let mut history = History::default();
        let mut edit = Edit::default();
        for height in [54., 137., 462.] {
            assert_eq!(fader_db(0., 30., height), 6);
            assert_eq!(fader_db(1000., 30., height), -48);
            for db in -48..=6 {
                let y = 36. + (height - 12.) * (1. - ardour::db_to_slider(db as f32));
                assert_eq!(fader_db(y, 30., height), db);
            }
        }
        for i in 0..3 {
            history.apply(&mut edit, |e| set_level(e, i, -13));
            for j in 0..3 {
                assert_eq!(level(&edit, j), if j == i { -13 } else { 0 });
            }
            history.undo(&mut edit);
            assert_eq!(edit, Edit::default());
            history.redo(&mut edit);
            assert_eq!(level(&edit, i), -13);
            history.undo(&mut edit);
        }
    }
}
