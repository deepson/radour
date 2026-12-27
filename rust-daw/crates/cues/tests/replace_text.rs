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

#[test]
fn ass_rewording_retains_soft_and_hard_breaks_in_a_custom_text_field() {
    let source = concat!(
        "[Events]\r\nFormat: Text, X-ID, Style, End, Actor, Start, Effect\r\n",
        "Dialogue: {\\k10\\i1}А, Б\\nВ\\hГ\\NД{\\i0},#17,Курсив,0:00:01.00,Ёж,0:00:00.99,fx\r\n",
    );
    let (raw, report) = replace_text(
        source.as_bytes(),
        0,
        "А, Б\nВ\u{a0}Г\nД",
        "Раз\nДва\u{a0}три\nЧетыре, пять",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        source.replace(r"А, Б\nВ\hГ\NД", r"Раз\nДва\hтри\NЧетыре, пять")
    );
    let cue = &report.cues[0];
    assert_eq!(
        (cue.start_ms, cue.end_ms, cue.actor.as_str()),
        (990, 1000, "Ёж")
    );
}

#[test]
fn srt_rewording_keeps_the_spelling_of_breaks_and_entities_inside_nested_tags() {
    let source = concat!(
        "1\r\n00:00:01,999 --> 00:00:02,000 X1:23\r\n",
        "<v Мая><b><i>А &#38; Б<BR />В&nbsp;Г\nД\rЕ\r\nЖ</i></b></v>\r\n",
    );
    let (raw, report) = replace_text(
        source.as_bytes(),
        0,
        "А & Б\nВ\u{a0}Г\nД\nЕ\nЖ",
        "Раз & два\nТри\u{a0}четыре\nПять\nШесть\nСемь",
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        source.replace(
            "А &#38; Б<BR />В&nbsp;Г\nД\rЕ\r\nЖ",
            "Раз &#38; два<BR />Три&nbsp;четыре\nПять\rШесть\r\nСемь"
        )
    );
    assert_eq!(report.cues[0].actor, "Мая");
}

#[test]
fn added_srt_break_uses_the_cues_own_line_ending() {
    for eol in ["\r", "\n", "\r\n"] {
        let source = format!(
            "1\r\n00:00:00,000 --> 00:00:00,001\r\nДа\r\n\r\n2{eol}00:00:00,001 --> 00:00:00,002{eol}Нет"
        );
        let (raw, report) = replace_text(source.as_bytes(), 1, "Нет", "Нет\nещё").unwrap();
        assert_eq!(
            std::str::from_utf8(&raw).unwrap(),
            format!("{source}{eol}ещё")
        );
        assert_eq!(parse(&raw).unwrap().cues, report.cues);
    }
}

#[test]
fn literal_and_escaped_copies_of_the_same_character_stay_in_order() {
    let source = "00:00:00,000 --> 00:00:00,001\nА Б &#1041; Б В";
    let (raw, _) = replace_text(source.as_bytes(), 0, "А Б Б Б В", "Г Б Б Б Д").unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        source.replace('А', "Г").replace('В', "Д")
    );
}

#[test]
fn srt_size_limit_counts_the_body_and_its_internal_breaks_only() {
    const LIMIT: usize = 256 * 1024;
    let word = "Я".repeat(LIMIT / 2 - 1);
    let source = format!(
        "1\r\n00:59:59,999 --> 01:00:00,000\r\n{word}\r\n\r\n\
         2\r\n01:00:00,000 --> 01:00:00,001\r\n{word}abc\r\n\r\n\
         3\r\n01:00:00,001 --> 01:00:00,002\r\nПосле"
    );
    let new = format!("{word}\nx");
    assert_eq!(new.len(), LIMIT);
    let (raw, report) = replace_text(source.as_bytes(), 0, &word, &new).unwrap();
    assert_eq!(report.cues.len(), 2);
    assert_eq!((report.skipped, report.first_bad_line), (1, Some(7)));
    assert_eq!(
        (report.cues[0].start_ms, report.cues[0].end_ms),
        (3_599_999, 3_600_000)
    );
    assert_eq!(report.cues[1].text, "После");
    assert!(
        raw == source
            .replacen(&word, &format!("{word}\r\nx"), 1)
            .as_bytes()
    );
    assert!(replace_text(&raw, 0, &new, &format!("{new}x")).is_err());
    let single = format!("00:00:00,000 --> 00:00:00,001\n{word}Ё");
    assert_eq!(parse(single.as_bytes()).unwrap().cues[0].text.len(), LIMIT);
}

#[test]
fn edit_last_tied_event_in_a_full_book_with_a_skipped_row_and_an_earlier_tail() {
    let mut source = String::from("[Events]\r\nFormat: Id, Start, Text, End, Name, Style\r\n");
    source.push_str("Dialogue: 0,0:00:00.01,Пустой интервал,0:00:00.01,,A\r\n");
    let row = "Dialogue: 1,0:00:00.01,{\\i1}Мы, тут{\\i0}\\Nснова,0:00:00.02,Я,A\r\n";
    source.push_str(&row.repeat(daw_cues::MAX_CUES - 2));
    let offset = source.len();
    source.push_str(row);
    let tail = "Dialogue: 2,0:00:00.00,Раньше,0:00:00.02,,Б";
    source.push_str(tail);
    let index = daw_cues::MAX_CUES - 1;
    let (raw, report) = replace_text(
        source.as_bytes(),
        index,
        "Мы, тут\nснова",
        "Мы, здесь\nснова",
    )
    .unwrap();
    assert_eq!((report.skipped, report.first_bad_line), (1, Some(3)));
    assert_eq!(report.cues.len(), daw_cues::MAX_CUES);
    assert_eq!(report.cues[0].text, "Раньше");
    assert_eq!(report.cues[index].text, "Мы, здесь\nснова");
    assert!(raw.starts_with(&source.as_bytes()[..offset]));
    assert_eq!(
        &raw[offset..],
        format!("{}{tail}", row.replace("тут", "здесь")).as_bytes()
    );
}

#[test]
fn quoted_srt_attributes_are_not_part_of_the_editable_text() {
    for attr in [
        r#"title="2 > 1""#,
        "title = 'цифра > знака'",
        "title='1 < 2 < 3'",
    ] {
        let source =
            format!("00:00:00,000 --> 00:00:00,001\n<font {attr} color=\"red\"><b>Ёж</b></font>");
        let report = parse(source.as_bytes()).unwrap();
        assert_eq!(report.cues[0].text, "Ёж");
        let (raw, _) = replace_text(source.as_bytes(), 0, "Ёж", "Лис").unwrap();
        assert_eq!(String::from_utf8(raw).unwrap(), source.replace("Ёж", "Лис"));
    }
}

#[test]
fn srt_voice_before_the_first_visible_character_survives_nested_markup() {
    let source = concat!(
        "00:00:00,000 --> 00:00:00,001\n",
        "{\\an8}<i><font color='red'> <V\tД'Артаньян><b>Голос: тут</b></v></font></i>\n\n",
        "00:00:00,001 --> 00:00:00,002\nЧужая <v Ника>роль</v>",
    );
    let report = parse(source.as_bytes()).unwrap();
    assert_eq!(report.cues[0].actor, "Д'Артаньян");
    assert_eq!(report.cues[1].actor, "");
    let (raw, after) = replace_text(source.as_bytes(), 0, "Голос: тут", "Снова здесь").unwrap();
    assert_eq!(after.cues[0].actor, "Д'Артаньян");
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        source.replace("Голос: тут", "Снова здесь")
    );
}

#[test]
fn utf16_ass_round_trip_preserves_64_columns_and_rejects_control_injection() {
    let extra: String = (0..59).map(|i| format!("X{i},")).collect();
    let source = format!(
        "\u{feff}[Script Info]\r\nTitle: 🎙️\r[Events]\n\
         Format: Start, Text, End, Style, {extra}Actor\r\n\
         Dialogue: 9999:59:59.98,{{\\an8\\pos(10,20)\\t(0,200,\\b1)\\k30}}Ёж, тут{{\\k10}}\\Nснова,9999:59:59.99,Курсив,{}Я",
        "данные,".repeat(59)
    );
    let old = "Ёж, тут\nснова";
    let new = "Он, здесь\nснова";
    for endian in [u16::to_le_bytes, u16::to_be_bytes] {
        let encode = |s: &str| s.encode_utf16().flat_map(endian).collect::<Vec<_>>();
        let data = encode(&source);
        let (raw, report) = replace_text(&data, 0, old, new).unwrap();
        assert_eq!(raw, encode(&source.replace("Ёж, тут", "Он, здесь")));
        let cue = &report.cues[0];
        assert_eq!(cue.actor, "Я");
        assert_eq!((cue.start_ms, cue.end_ms), (35_999_999_980, 35_999_999_990));
        assert_eq!(replace_text(&raw, 0, new, old).unwrap().0, data);
        for bad in [
            "Заменить оба слога",
            "{\\r}тут\nснова",
            "Он\\Nтут\nснова",
            "Он\\hтут\nснова",
            "Он\u{1b}тут\nснова",
            "Он\0тут\nснова",
            "Он\rтут\nснова",
        ] {
            assert!(replace_text(&data, 0, old, bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse(&data).unwrap().cues[0].text, old);
    }
}
