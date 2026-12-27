// SPDX-License-Identifier: GPL-3.0-or-later
use super::super::super::cues::{CueOptions, Sheet};
use super::{Location, Panel};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use daw_lab_core::review::notes::CueMark;

fn embedded(srt: &str) -> Sheet {
    let encoded = BASE64_STANDARD.encode(srt.as_bytes());
    let xml = format!(
        r#"<Session><Extra><DAWLabSubtitles version="1"><Chunk>{encoded}</Chunk></DAWLabSubtitles></Extra></Session>"#
    );
    Sheet::load(&xml, 48000, &CueOptions::default())
        .unwrap()
        .unwrap()
}

fn cue<'a>(sheet: &'a Sheet, mark: &CueMark) -> Option<Location<'a>> {
    let (index, changed) = sheet.marked(mark)?;
    Some(Location::Cue {
        sheet,
        index,
        changed,
    })
}

#[test]
fn edit_one_of_two_simultaneous_cues_and_check_the_actual_start_before_jumping() {
    let srt = "1\n00:00:02,000 --> 00:00:03,000\nОдин\n\n2\n00:00:02,000 --> 00:00:03,000\nДва\n";
    let mut sheet = embedded(srt);
    let first = sheet.mark(0).unwrap();
    let second = sheet.mark(1).unwrap();
    assert_eq!(sheet.bounds(1), (96000, 144000, 0));
    let before = cue(&sheet, &second).unwrap();
    assert!(before.cue_warning().is_none());
    assert!(before.jump_error(96000, |_| true).is_some());
    assert!(before.jump_error(144000, |_| true).is_none());
    let (_, edit) = daw_cues::replace_text(srt.as_bytes(), 1, "Два", "Правка").unwrap();
    sheet.rows = edit.cues.into();
    let edited = cue(&sheet, &second).unwrap();
    assert_eq!(edited.label(48000), "Текст изменён");
    assert!(edited.cue_warning().is_some());
    assert!(edited.jump_error(144000, |_| true).is_none());
    assert_eq!(cue(&sheet, &first).unwrap().label(48000), "Реплика");
    let other = embedded(&srt.replace("Один", "Другой текст"));
    assert!(cue(&other, &second).is_none());
    assert!(
        cue(&embedded(srt), &second)
            .unwrap()
            .cue_warning()
            .is_none()
    );
}

#[test]
fn hidden_track_prevents_navigation_but_preserves_the_last_sample() {
    let pos = Location::Audio {
        start: 47999,
        end: 48000,
        track: Some("12"),
    };
    assert!(pos.jump_error(48000, |_| false).is_some());
    assert!(pos.jump_error(48000, |id| id == "12").is_none());
    assert!(pos.jump_error(47999, |_| true).is_some());
    assert!(Location::Text.jump_error(48000, |_| true).is_some());
}

#[test]
fn selecting_a_row_clears_the_previous_clipboard_message() {
    let mut panel = Panel {
        id: "old".into(),
        open_only: false,
        message: Some("Скопировано".into()),
        paste: None,
        picture: None,
    };
    panel.select("new".into());
    assert_eq!(panel.id, "new");
    assert!(panel.message.is_none());
}

#[test]
fn hiding_a_resolved_note_never_exposes_its_neighbour_as_the_active_row() {
    use daw_lab_core::review::notes::{Book, Target};
    let book = Book::default();
    let mut rows = [
        book.add("i", 1, 48000, "Одинаково", Target::Text {})
            .unwrap(),
        book.add("i", 2, 48000, "Одинаково", Target::Text {})
            .unwrap(),
    ];
    let mut p = Panel {
        id: rows[0].id.clone(),
        open_only: false,
        message: Some("Скопировано".into()),
        paste: None,
        picture: None,
    };
    p.filter(true);
    assert!(p.message.is_none());
    rows[0].resolved = true;
    assert_eq!(p.list(&rows).selected(), None);
    assert_eq!(p.list(&rows).step(1), Some(&rows[1]));
    p.filter(false);
    assert_eq!(p.list(&rows).selected(), Some(0));
    p.filter(true);
    rows[0].resolved = false;
    assert_eq!(p.list(&rows).selected(), Some(0));
    assert_eq!(p.list(&rows[1..]).selected(), None);
}

#[test]
fn missing_links_are_distinct_from_text_and_hidden_tracks() {
    use super::FindOpen::{Missing, Next, Previous};
    let hidden = Location::Audio {
        start: 4,
        end: 5,
        track: Some("2"),
    };
    assert!(Next.matches(Ok(hidden), 5, |id| id == "2"));
    assert!(!Previous.matches(Ok(hidden), 5, |_| false));
    assert!(!Missing.matches(Ok(hidden), 5, |_| false));
    assert!(!Previous.matches(Ok(hidden), 4, |_| true));
    assert!(!Next.matches(Ok(Location::Text), 5, |_| true));
    assert!(!Missing.matches(Ok(Location::Text), 5, |_| true));
    assert!(!Next.matches(Err("Нет дубля"), 5, |_| true));
    assert!(Missing.matches(Err("Нет дубля"), 5, |_| true));
}

#[test]
fn moved_frames_show_both_numbers_and_keep_the_original_when_unavailable() {
    use daw_lab_core::review::notes::{Book, Target};
    use daw_lab_core::review::picture::{FULL, FrameMark, Position};
    let mark = FrameMark {
        source: 10,
        media_revision: "a".repeat(64),
        source_ticks: 25000,
        ticks_per_second: 25000,
        frame_ticks: 1000,
        original_insert: 1,
        original_frame: 25,
        area: FULL,
    };
    let pos = Position {
        insert: 3,
        frame: 40,
        start: 76800,
        end: 78720,
    };
    assert_eq!(Location::Frame(&mark, pos).label(48000), "Кадр 25 → 40");
    let n = Book::default()
        .add("i", 1, 48000, "Рука", Target::Frame { mark })
        .unwrap();
    assert_eq!(super::missing_label(&n.target), "Кадр · нет связи");
    assert!(super::original(&n).contains("кадр 25"));
}
