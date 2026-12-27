// SPDX-License-Identifier: GPL-3.0-or-later
use daw_cues::{parse, replace_text};

#[test]
fn ass_custom_order_tied_events_and_mixed_line_endings() {
    let source = concat!(
        "\u{feff}[Script Info]\r\n; keep this line\r\n[V4+ Styles]\nStyle: original\r",
        "[Events]\r\nFormat: Start, Text, Name, End\n",
        "Dialogue: 0:00:07.00,Позже,Ю,0:00:08.00\r\n",
        "Dialogue: broken\r\n",
        "Dialogue: 0:00:01.00,Тут,А,0:00:02.30\n",
        "Dialogue: 0:00:01.00,{\\i1}Мы, тут{\\i0}\\Nснова,Б,0:00:03.70\r\n",
        "Comment: this stays\n",
    );
    let (raw, report) =
        replace_text(source.as_bytes(), 1, "Мы, тут\nснова", "Мы, рядом\nснова").unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        source.replace("Мы, тут", "Мы, рядом")
    );
    assert_eq!(report.cues[1].actor, "Б");
    assert_eq!(report.cues[1].text, "Мы, рядом\nснова");
    assert_eq!(report.skipped, 1);
    assert_eq!(report.cues[0].text, "Тут");
    assert_eq!(report.cues[2].text, "Позже");
}

#[test]
fn speaker_markup_entities_and_utf16_are_preserved() {
    let s = "7\r\n00:00:01,000 --> 00:00:02,000 position:10%\r\n<v Zoe><i>🎙️ &amp; дом</i>\r\nпривет\r\n\r\n8\r\n00:00:02,000 --> 00:00:04,000\r\nВторая\r\n";
    for little in [true, false] {
        let encode = |s: &str| {
            let bytes = if little {
                u16::to_le_bytes
            } else {
                u16::to_be_bytes
            };
            std::iter::once(0xfeff)
                .chain(s.encode_utf16())
                .flat_map(bytes)
                .collect::<Vec<u8>>()
        };
        let (raw, report) =
            replace_text(&encode(s), 0, "🎙️ & дом\nпривет", "🎙️ & <дом>\nпривет").unwrap();
        assert_eq!(raw, encode(&s.replace("дом", "&lt;дом&gt;")));
        assert_eq!(report.cues[0].actor, "Zoe");
        let (raw, _) = replace_text(&raw, 1, "Вторая", "Ещё\nодна").unwrap();
        assert_eq!(
            raw,
            encode(
                &s.replace("дом", "&lt;дом&gt;")
                    .replace("Вторая", "Ещё\r\nодна")
            )
        );
    }
}

#[test]
fn edits_keep_overlapping_duplicates_distinct() {
    let cue = "00:00:03,000 --> 00:00:05,000\nДубль\n\n";
    let s = cue.repeat(2);
    for value in ["Дубль!", "!Дубль", "Дуб", "Дубль & дубль"] {
        let (raw, report) = replace_text(s.as_bytes(), 1, "Дубль", value).unwrap();
        assert!(raw.starts_with(cue.as_bytes()));
        assert_eq!(report.cues[1].text, value);
        assert_eq!(report.cues[0].text, "Дубль");
    }
}

#[test]
fn reject_moves_across_styles_new_roles_and_stale_changes() {
    let s = "00:00:01,000 --> 00:00:02,000\nА: <i>тут</i> и там\n".as_bytes();
    let expected = "А: тут и там";
    for value in [
        "Б: тут и там",
        "А: везде",
        "А: тут\n\nтам",
        expected,
        "",
        " А: тут",
    ] {
        assert!(replace_text(s, 0, expected, value).is_err(), "{value}");
    }
    assert!(replace_text(s, 1, expected, "А: не тут").is_err());
    assert!(replace_text(s, 0, "другая редакция", "А: не тут").is_err());
    assert_eq!(parse(s).unwrap().cues[0].text, expected);
}

#[test]
fn ass_drawings_stay_hidden_and_only_the_changed_run_is_updated() {
    let s = "[Events]\nFormat: Start,End,Text\nDialogue:0:00:01.00,0:00:02.00,{\\p1}m 0 0 l 10 0{\\p0}Сцена\\Nвторая\n";
    let old = "Сцена\nвторая";
    let (raw, _) = replace_text(s.as_bytes(), 0, old, "Сцена\nтретья").unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        s.replace("вторая", "третья")
    );
    assert!(replace_text(s.as_bytes(), 0, old, "{\\b1}Сцена\nвторая").is_err());
}
