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
        message: Some("Скопировано".into()),
        paste: None,
        picture: None,
    };
    panel.select("new".into());
    assert_eq!(panel.id, "new");
    assert!(panel.message.is_none());
}
