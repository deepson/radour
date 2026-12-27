// SPDX-License-Identifier: GPL-3.0-or-later
//! Edit the embedded document by changing only the visible text of one cue.
//! Preserve the source encoding, comments, line endings and formatting.
use crate::{MAX_BYTES, MAX_TEXT, Report, decode, markup, normalize, parse, scan};
use std::borrow::Cow;
use std::ops::Range;

/// Convert an offset in the line-normalised source back to the original UTF-8
/// view. A CRLF occupies two bytes there but only one byte in the parser.
fn physical(text: &str, offset: usize) -> usize {
    let mut at = 0;
    for _ in 0..offset {
        if text.as_bytes().get(at..at + 2) == Some(b"\r\n") {
            at += 1;
        }
        at += 1;
    }
    at
}

fn write(data: &[u8], text: &str, range: Range<usize>, value: &str) -> Result<Vec<u8>, String> {
    let a = physical(text, range.start);
    let b = physical(text, range.end);
    let eol = if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') {
        "\r"
    } else {
        "\n"
    };
    let value = value.replace('\n', eol);
    let utf16 = data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]);
    let out = if utf16 {
        let encode = if data[0] == 0xff {
            u16::to_le_bytes
        } else {
            u16::to_be_bytes
        };
        let prefix = 2 + text[..a].encode_utf16().count() * 2;
        let end = prefix + text[a..b].encode_utf16().count() * 2;
        let mut bytes = Vec::with_capacity(data.len());
        bytes.extend_from_slice(&data[..prefix]);
        bytes.extend(value.encode_utf16().flat_map(encode));
        bytes.extend_from_slice(&data[end..]);
        bytes
    } else {
        let bom = data.len() - text.len();
        let mut bytes = Vec::with_capacity(data.len());
        bytes.extend_from_slice(&data[..bom + a]);
        bytes.extend_from_slice(value.as_bytes());
        bytes.extend_from_slice(&data[bom + b..]);
        bytes
    };
    if out.len() > MAX_BYTES {
        return Err("Документ после правки превышает 32 МиБ".into());
    }
    Ok(out)
}

fn patch<'a>(
    field: &str,
    ass: bool,
    old: &str,
    new: &'a str,
) -> Result<(Range<usize>, &'a str), String> {
    let mut chars = Vec::new();
    markup::visit(field, ass, |c, range| chars.push((c, range)));
    let first = chars
        .iter()
        .position(|(c, _)| !c.is_whitespace())
        .ok_or("Пустая реплика")?;
    let chars = &chars[first..];
    let last = chars
        .iter()
        .rposition(|(c, _)| !c.is_whitespace())
        .ok_or("Пустая реплика")?;
    let chars = &chars[..=last];
    if !chars.iter().map(|(c, _)| *c).eq(old.chars()) {
        return Err("Исходный текст изменился".into());
    }
    let head = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let start = new.char_indices().nth(head).map_or(new.len(), |(i, _)| i);
    let tail = chars[head..]
        .iter()
        .rev()
        .zip(new[start..].chars().rev())
        .take_while(|((a, _), b)| a == b)
        .count();
    let end = new.len()
        - new
            .chars()
            .rev()
            .take(tail)
            .map(char::len_utf8)
            .sum::<usize>();
    let changed = &chars[head..chars.len() - tail];
    if changed.windows(2).any(|p| p[0].1.end != p[1].1.start) {
        return Err("Правка пересекает разметку. Измените один оформленный фрагмент за раз".into());
    }
    let span = if let (Some(a), Some(b)) = (changed.first(), changed.last()) {
        a.1.start..b.1.end
    } else {
        let offset = if head == 0 {
            chars[0].1.start
        } else {
            chars[head - 1].1.end
        };
        offset..offset
    };
    Ok((span, &new[start..end]))
}

/// Replace plain text in a single chronological cue. A stale selection or any
/// change to the actor, timing, siblings or parser diagnostics rejects the edit.
/// Only invoke on the project owner away from the real-time thread.
pub fn replace_text(
    data: &[u8],
    index: usize,
    expected: &str,
    new: &str,
) -> Result<(Vec<u8>, Report), String> {
    if new.is_empty()
        || new.trim() != new
        || new.len() > MAX_TEXT
        || new == expected
        || new.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err("Проверьте новый текст реплики".into());
    }
    let original = decode(data)?;
    let source = normalize(Cow::Borrowed(&original));
    let mut spans = Vec::new();
    let (mut before, ass) = scan(&source, &mut |span| spans.push(span))?;
    let mut order: Vec<usize> = (0..before.cues.len()).collect();
    order.sort_by_key(|&i| before.cues[i].start_ms);
    let i = *order.get(index).ok_or("Реплика не найдена")?;
    if before.cues[i].text != expected {
        return Err("Текст реплики уже изменился".into());
    }
    let span = spans.get(i).ok_or("Не найдены границы текста")?;
    let (range, replacement) = patch(&source[span.clone()], ass, expected, new)?;
    let encoded = if ass {
        if replacement.contains(['{', '}']) {
            return Err("Используйте обычный текст без тегов ASS".into());
        }
        replacement.replace('\n', r"\N")
    } else {
        replacement
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let raw = write(
        data,
        &original,
        span.start + range.start..span.start + range.end,
        &encoded,
    )?;
    let after = parse(&raw)?;
    if before.skipped != after.skipped || before.cues.len() != after.cues.len() {
        return Err("Изменились границы реплик".into());
    }
    before.cues[i].text = new.into();
    if order
        .iter()
        .zip(&after.cues)
        .any(|(&n, row)| before.cues[n] != *row)
    {
        return Err("Правка влияет на роль, разметку или соседние реплики".into());
    }
    Ok((raw, after))
}
