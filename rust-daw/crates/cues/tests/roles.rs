// SPDX-License-Identifier: GPL-3.0-or-later
use daw_cues::{MAX_CUES, actor_pattern, filter, parse, replace_text};
use std::fmt::Write;

#[test]
fn leading_escaped_spaces_cannot_let_a_spoken_label_steal_the_voice() {
    for space in [" ", "\u{a0}", "&nbsp;", "&#160;", "&#x20;", "&#32;&nbsp;"] {
        let file = format!(
            "1\r\n00:00:01,000 --> 00:00:03,000\r\n\
             <i>{space}<v Ника>Ян: сюда</v></i>\r\n"
        );
        let report = parse(file.as_bytes()).unwrap();
        let cue = &report.cues[0];
        assert_eq!(cue.text, "Ян: сюда");
        assert_eq!(cue.actor, "Ника", "leading space {space:?}");
        let (raw, saved) = replace_text(file.as_bytes(), 0, "Ян: сюда", "Ян, сюда!").unwrap();
        assert_eq!(raw, file.replace("Ян: сюда", "Ян, сюда!").as_bytes());
        assert_eq!(saved.cues[0].actor, "Ника");
    }
}

#[test]
fn voice_entities_match_the_literal_ass_name_without_rewriting_the_source() {
    let source = concat!(
        "00:00:01,000 --> 00:00:02,000\n",
        "<b><v &#x401;ж &amp; Лев [1]+>Раз &amp; два</v></b>\n\n",
        "00:00:01,000 --> 00:00:02,000\n",
        "<v &amp;amp; &lt; &unknown; &#0; &#10;>Три</v>\n\n",
        "00:00:01,000 --> 00:00:02,000\n",
        "&#1040;<v Другая>Чужой текст</v>\n",
    );
    let ass = concat!(
        "[Events]\nFormat: Text, End, Name, Start\n",
        "Dialogue: Раз, два,0:00:02.00,Ёж & Лев [1]+,0:00:01.00\n",
        "Dialogue: Три,0:00:02.00,Ёж &amp; Лев [1]+,0:00:01.00\n",
    );
    let srt = parse(source.as_bytes()).unwrap();
    let ass = parse(ass.as_bytes()).unwrap();
    let actors: Vec<_> = srt
        .cues
        .iter()
        .chain(&ass.cues)
        .map(|row| row.actor.as_str())
        .collect();
    assert_eq!(actors[0], "Ёж & Лев [1]+");
    assert_eq!(actors[1], "&amp; < &unknown; &#0; &#10;");
    assert_eq!(actors[2], "");
    assert_eq!(actors[4], "Ёж &amp; Лев [1]+");
    assert_eq!(filter(&actor_pattern(actors[3]), &actors).unwrap(), [0, 3]);
    assert_eq!(filter("^$", &actors).unwrap(), [2]);
    assert_eq!(filter("", &actors).unwrap(), [0, 1, 2, 3, 4]);
    let (raw, after) = replace_text(source.as_bytes(), 0, "Раз & два", "Уже & три").unwrap();
    assert_eq!(
        raw,
        source.replace("Раз &amp; два", "Уже &amp; три").as_bytes()
    );
    assert_eq!(after.cues[0].actor, actors[0]);
}

#[test]
fn an_empty_pattern_still_checks_the_actor_size_like_the_c_bridge() {
    let valid = "ю".repeat(2048);
    let invalid = format!("{valid}x");
    for pattern in ["", "^$", "."] {
        assert!(filter(pattern, &[&valid, ""]).is_ok());
        assert!(filter(pattern, &["", &invalid]).is_err());
    }
}

#[test]
fn full_cast_keeps_equal_starts_original_ids_and_markup_through_an_edit() {
    let mut source = String::from("[Events]\r\nFormat: X-Id, Actor, Text, End, Start, Style\r\n");
    let cast = [
        "Ян",
        "Ника [1]+",
        "",
        "НИКА [1]+",
        "Ника 1",
        "Д'Артаньян",
        "Ян",
    ];
    let mut expected = Vec::new();
    for i in 0..MAX_CUES {
        let name = cast[i % cast.len()];
        let start = (i * 13) % 97;
        let end = if i % 5 == 0 { 5900 } else { start + 1 };
        writeln!(
            source,
            "Dialogue: {i},{name},{{\\i1}}Слово, {i}{{\\i0}}\\Nтут,0:00:{:02}.{:02},0:00:00.{start:02},База\r",
            end / 100, end % 100
        ).unwrap();
        expected.push((start, i, name, end));
    }
    expected.sort_unstable();
    let target = expected.iter().rposition(|r| r.2 == cast[1]).unwrap();
    let id = expected[target].1;
    let old = format!("Слово, {id}\nтут");
    let new = format!("Слово, {id}\nтам");
    let t = std::time::Instant::now();
    let (raw, report) = replace_text(source.as_bytes(), target, &old, &new).unwrap();
    eprintln!("100k unsorted ASS, replace and verify {:?}", t.elapsed());
    let from = format!("Слово, {id}{{\\i0}}\\Nтут");
    assert!(
        raw == source
            .replace(&from, &from.replace("тут", "там"))
            .as_bytes()
    );
    assert_eq!(report.cues.len(), MAX_CUES);
    assert_eq!(report.skipped, 0);
    for (row, &(start, _, name, end)) in report.cues.iter().zip(&expected) {
        assert_eq!(
            (row.start_ms, row.end_ms),
            (start as i64 * 10, end as i64 * 10)
        );
        assert_eq!(row.actor, name);
    }
    let names: Vec<_> = report.cues.iter().map(|r| r.actor.as_str()).collect();
    for pattern in ["", "^$", r"(?i)^Ника \[1\]\+$", "^Ян$", "нет"] {
        let regex = regex::Regex::new(pattern).unwrap();
        let ids = filter(pattern, &names).unwrap();
        assert!(
            ids.into_iter().eq(expected
                .iter()
                .enumerate()
                .filter_map(|(i, r)| regex.is_match(r.2).then_some(i)))
        );
    }
    assert!(filter("(", &names).is_err());
    let t = std::time::Instant::now();
    for _ in 0..8 {
        std::hint::black_box(filter(r"(?i)^Ника \[1\]\+$", &names).unwrap());
    }
    eprintln!("8 role filters, 100k {:?}", t.elapsed());
}

#[test]
fn the_transition_to_a_large_cast_preserves_every_hit_in_file_order() {
    let many: Vec<_> = (0..1000).map(|i| format!("Голос {i}")).collect();
    let mut actors = vec![""; 321];
    actors.extend(many.iter().map(String::as_str));
    actors.extend(many.iter().rev().map(String::as_str));
    actors.extend(["", "Голос 15", "Голос 16", "голос 16", ""]);
    for pattern in [
        "",
        "^$",
        "(?i)^голос 1$",
        "^Голос 15$",
        "^Голос 16$",
        "(?i)^голос 16$",
        r"\d+$",
        ".*",
        "^нет$",
    ] {
        let reference = regex::Regex::new(pattern).unwrap();
        let hits = filter(pattern, &actors).unwrap();
        assert!(
            hits.into_iter().eq(actors
                .iter()
                .enumerate()
                .filter_map(|(i, name)| reference.is_match(name).then_some(i)))
        );
    }
}

#[test]
fn literal_shortcuts_cannot_change_user_regex_semantics() {
    let names = [
        "", "я", "Я", "Я\n", "a", "Б", "A|Б", "[1]+", "1", "$", "^$", "\\", r"\d", r"\n", "a.b",
        "a?b", "()", "x{2}", "(?i)я", r"\A", "##&~-", "🎙",
    ];
    for (i, &name) in names.iter().enumerate() {
        let pattern = actor_pattern(name);
        assert_eq!(filter(&pattern, &names).unwrap(), [i], "{pattern:?}");
    }
    for p in [
        r"^\d$", "^Я|Б$", "^.$", "^[^а]$", "^(?i)я$", r"^\x61$", r"^\$$", r"^\$", r"^\n$", r"^\A$",
        "^\\", "^[$", r"^\k$", "^(?:)$", "^Я$",
    ] {
        let reference = regex::Regex::new(p);
        let got = filter(p, &names);
        if let Ok(re) = reference {
            let expected: Vec<_> = (0..names.len())
                .filter(|&i| re.is_match(names[i]))
                .collect();
            assert_eq!(got.unwrap(), expected, "{p:?}");
        } else {
            assert!(got.is_err(), "{p:?}");
        }
    }
}

#[test]
fn edit_each_rank_of_identical_subtitles_with_unsorted_ties_and_skips() {
    let mut file = String::from("[Events]\rFormat: Text, X, Start, Name, End\r\n");
    let mut order = Vec::new();
    for i in 0..127 {
        if i % 13 == 0 {
            file.push_str("Dialogue: broken\r\n");
        }
        let start = (i * 13) % 7;
        order.push((start, i));
        let eol = ["\n", "\r", "\r\n"][i % 3];
        write!(
            file,
            "Dialogue: {{\\b1}}Раз, два{{\\b0}}\\Nда,{i},0:00:00.{start:02},Ян,0:00:05.00{eol}"
        )
        .unwrap();
    }
    order.sort_unstable();
    for (rank, &(_, id)) in order.iter().enumerate() {
        let (raw, report) =
            replace_text(file.as_bytes(), rank, "Раз, два\nда", "Раз, два\nда!").unwrap();
        let wanted = file.replace(&format!(r"\Nда,{id},"), &format!(r"\Nда!,{id},"));
        assert!(raw == wanted.as_bytes(), "sorted rank {rank}, source {id}");
        assert_eq!(report.cues[rank].text, "Раз, два\nда!");
        assert_eq!(report.skipped, 10);
        assert_eq!(report.first_bad_line, Some(3));
        assert!(report.cues.iter().is_sorted_by_key(|row| row.start_ms));
    }
}

#[test]
fn growing_one_cue_keeps_a_single_output_buffer_in_either_encoding() {
    let base = "\u{feff}1\r\n00:00:02,000 --> 00:00:05,000\r\n<v Вера>Да</v>\r\r\n\
                2\r00:00:01,000 --> 00:00:03,000\rДо\r\n";
    for endian in [
        None,
        Some(u16::to_le_bytes as fn(u16) -> [u8; 2]),
        Some(u16::to_be_bytes),
    ] {
        let encode = |text: &str| match endian {
            Some(bytes) => text.encode_utf16().flat_map(bytes).collect::<Vec<_>>(),
            None => text.as_bytes().to_vec(),
        };
        let original = encode(base);
        let (raw, report) = replace_text(&original, 1, "Да", "Да🎙").unwrap();
        assert_eq!(raw, encode(&base.replace("Да", "Да🎙")));
        assert!(raw.capacity() < 2 * original.len());
        assert_eq!(report.cues[0].text, "До");
        assert_eq!(report.cues[1].actor, "Вера");
        assert_eq!(replace_text(&raw, 1, "Да🎙", "Да").unwrap().0, original);
    }
}
