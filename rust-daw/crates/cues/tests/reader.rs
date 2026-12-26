// SPDX-License-Identifier: GPL-3.0-or-later
use daw_cues::{MAX_CUES, MAX_PATTERN, filter, parse};
use std::fmt::Write;

#[test]
fn ass_shared_fixture() {
    let report = parse(include_bytes!("dialogue.ass")).unwrap();
    assert_eq!(report.cues.len(), 3);
    assert_eq!((report.skipped, report.first_bad_line), (1, Some(9)));
    assert!(report.warning().contains('9'));
    let rows = report.cues;
    assert_eq!(rows[0].actor, "Анна");
    assert_eq!(rows[0].text, "В пять, если успею.");
    assert_eq!((rows[0].start_ms, rows[0].end_ms), (1500, 3500));
    assert_eq!(rows[1].actor, "Пётр");
    assert_eq!(rows[1].text, "Всем\u{a0}добрый вечер!");
    assert_eq!((rows[1].start_ms, rows[1].end_ms), (1500, 5300));
    assert_eq!(rows[2].actor, "Лев");
    assert_eq!(rows[2].text, "Во сколько,\nты сказал?");
    assert_eq!((rows[2].start_ms, rows[2].end_ms), (2070, 4150));
    let actors: Vec<_> = rows.iter().map(|r| r.actor.as_str()).collect();
    assert_eq!(filter("(?i)^(пётр|лев)$", &actors).unwrap(), [1, 2]);
}

#[test]
fn ssa_default_and_changed_formats() {
    let data = r"[events]
dIaLoGuE: Marked=0,0:00:00.02,0:00:00.6,Default,Я,0,0,0,,{\k10}Да{\k20}!
Format: Start, End, Text
Dialogue: 0:00:12.11,0:00:12.12,{\p1}m 0 0 l 50 50{\p0}Привет\nвсем
Format: Start, Start, End, Text
Dialogue: 0:00:12.11,0:00:13.12,0:00:14.11,Пропуск
Format: START, END, text
Dialogue: 0:00:12.11,0:00:13.12,Последняя, с запятой.";
    let report = parse(data.as_bytes()).unwrap();
    assert_eq!(report.skipped, 1);
    let rows = report.cues;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].actor, "Я");
    assert_eq!(rows[0].text, "Да!");
    assert_eq!((rows[0].start_ms, rows[0].end_ms), (20, 600));
    assert_eq!(rows[1].actor, "");
    assert_eq!(rows[1].text, "Привет\nвсем");
    assert_eq!(rows[2].text, "Последняя, с запятой.");
}

#[test]
fn srt_bom_and_crlf_and_actors() {
    let file = "\u{feff}1\r\n100:00:01.001 --> 100:00:02,002 X1:23\r\n\
        <i>Ольга:</i> Тест &amp; &#x0410;\r\nЕщё &#33; 🎙\r\n \r\n\
        3\r\n1:02:03.04-->1:02:03,5\r\n<v Герой>До<br/>завтра</v>";
    let report = parse(file.as_bytes()).unwrap();
    assert!(report.warning().is_empty());
    assert_eq!(report.cues.len(), 2);
    let rows = report.cues;
    assert_eq!(rows[0].actor, "Герой");
    assert_eq!(rows[0].text, "До\nзавтра");
    assert_eq!((rows[0].start_ms, rows[0].end_ms), (3_723_040, 3_723_500));
    assert_eq!(rows[1].actor, "Ольга");
    assert_eq!(rows[1].text, "Ольга: Тест & А\nЕщё ! 🎙");
    assert_eq!(
        (rows[1].start_ms, rows[1].end_ms),
        (360_001_001, 360_002_002)
    );
    for encode in [u16::to_le_bytes, u16::to_be_bytes] {
        let data = file.encode_utf16().flat_map(encode).collect::<Vec<_>>();
        assert_eq!(parse(&data).unwrap().cues, rows);
    }
}

#[test]
fn srt_skips_bad_and_recovers_without_blank_separator() {
    let data = "1
00:60:00,000 --> 00:01:00,001
Invalid minute

2
00:00:00,001 --> 00:00:00,001
Empty interval

00:00:00,002 --> 00:00:00,003
<i></i>

00:00:00,002 --> 00:00:00,003
1 < 2 && 2 > 1
17
00:00:00,003 --> 00:00:00,004
12:00
00:00:00,004 --> 00:00:00,005
[Events]";
    let report = parse(data.as_bytes()).unwrap();
    assert_eq!((report.skipped, report.first_bad_line), (3, Some(2)));
    assert_eq!(report.cues.len(), 3);
    assert_eq!(report.cues[0].text, "1 < 2 && 2 > 1");
    assert_eq!(report.cues[1].text, "12:00");
    assert_eq!(report.cues[2].text, "[Events]");
    assert!(report.cues.iter().all(|c| c.actor.is_empty()));
}

#[test]
fn invalid_inputs_are_errors() {
    for data in [
        b"".as_slice(),
        b"\xfe\xff\x00",
        b"\xff\xfe\x00\xd8",
        b"\xff",
        b"test\0text",
        b"[Events]\nDialogue: bad",
        b"123456789012345:00:00.1 --> 1:00:00.2\ntext",
        b"0:00:00.1234 --> 1:00:00.2\ntext",
        b"0:00:00.00 --> 1:00:00.2\n",
    ] {
        assert!(parse(data).is_err());
    }
}

#[test]
fn actor_regex() {
    let names = ["Аня", "АНЯ", "", "John"];
    assert_eq!(filter("", &names).unwrap(), [0, 1, 2, 3]);
    assert_eq!(filter("^$", &names).unwrap(), [2]);
    assert_eq!(filter("Аня", &names).unwrap(), [0]);
    assert_eq!(filter(r"^\p{Cyrillic}+$", &names).unwrap(), [0, 1]);
    assert!(filter("[", &[]).is_err());
    assert!(filter("x{10000000}", &names).is_err());
    assert!(filter(&"x".repeat(MAX_PATTERN + 1), &names).is_err());
    assert!(filter("", &vec![""; MAX_CUES + 1]).is_err());
}

#[test]
fn twelve_thousand_overlaps_are_stable_and_searchable() {
    let mut source = String::from("[Events]\nFormat: Actor, Start, End, Text\n");
    let prefix = "а".repeat(64);
    for i in 0..12_000 {
        let ending = if i % 2 == 0 { "б" } else { "" };
        writeln!(
            source,
            "Dialogue: {prefix}{ending},0:00:01.00,0:00:03.09,{i}"
        )
        .unwrap();
    }
    let report = parse(source.as_bytes()).unwrap();
    let mut actors = Vec::new();
    assert_eq!(report.cues.len(), 12_000);
    for (i, row) in report.cues.iter().enumerate() {
        assert_eq!(row.text, i.to_string());
        actors.push(row.actor.as_str());
    }
    // A backtracking regex engine can take exponential time on this case.
    let hits = filter("^(а+)+$", &actors).unwrap();
    assert_eq!(hits.len(), 6000);
    assert!(hits.into_iter().eq((1..12_000).step_by(2)));
}

#[test]
fn bad_ass_fields_and_excessive_text_are_skipped() {
    let bad = "x".repeat(256 * 1024 + 1);
    let source = format!(
        "[Events]\nFormat: Start, End, Text\nDialogue 0:00:00.01,0:00:02.03,broken\nDialogue: 0:00:00.01,0:00:02.03,{bad}\nDialogue: 0:00:00.01,0:00:02.03,ok"
    );
    let report = parse(source.as_bytes()).unwrap();
    assert_eq!(report.cues.len(), 1);
    assert_eq!(report.cues[0].text, "ok");
    assert_eq!(report.first_bad_line, Some(3));
    assert_eq!(report.skipped, 2);
}

#[test]
fn too_many_cues_is_not_a_silent_truncation() {
    let data = "0:00:01.00 --> 0:00:02.00\nx\n\n".repeat(MAX_CUES + 1);
    assert!(
        parse(data.as_bytes())
            .unwrap_err()
            .contains(&MAX_CUES.to_string())
    );
}
