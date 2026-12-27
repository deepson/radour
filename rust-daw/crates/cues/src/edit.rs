// SPDX-License-Identifier: GPL-3.0-or-later
//! Edit the embedded document by changing only the visible text of one cue.
//! Preserve the source encoding, comments, line endings and formatting.
use crate::{MAX_BYTES, MAX_TEXT, Report, decode, markup, normalize, scan};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

/// Map a normalised field back to the original decoded bytes. Only CRLF
/// changes length. Both ends are between characters, never inside a CRLF.
fn physical(text: &str, mut span: Range<usize>) -> Range<usize> {
    for (pos, _) in text.match_indices("\r\n") {
        if pos >= span.end {
            break;
        }
        if pos < span.start {
            span.start += 1;
        }
        span.end += 1;
    }
    span
}

fn write(data: &[u8], text: &str, range: Range<usize>, value: &str) -> Result<Vec<u8>, String> {
    let (a, b) = (range.start, range.end);
    let utf16 = data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]);
    let (start, end, size) = if utf16 {
        let start = 2 + text[..a].encode_utf16().count() * 2;
        let end = start + text[a..b].encode_utf16().count() * 2;
        (start, end, value.encode_utf16().count() * 2)
    } else {
        let bom = data.len() - text.len();
        (bom + a, bom + b, value.len())
    };
    // A one-byte extension must not double the allocation for the whole
    // document. Check the actual encoded size before copying any prefix.
    let len = data.len() - (end - start) + size;
    if len > MAX_BYTES {
        return Err("Документ после правки превышает 32 МиБ".into());
    }
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&data[..start]);
    if utf16 {
        let encode = if data[0] == 0xff {
            u16::to_le_bytes
        } else {
            u16::to_be_bytes
        };
        out.extend(value.encode_utf16().flat_map(encode));
    } else {
        out.extend_from_slice(value.as_bytes());
    }
    out.extend_from_slice(&data[end..]);
    Ok(out)
}

// Reuse the spelling of breaks and escaped characters in occurrence order
// within this run. Re-encoding a soft \n as \N changes ASS wrapping, and an
// SRT <br> must not turn into a physical line that can split the cue.
fn encode(
    field: &str,
    changed: &[(char, Range<usize>)],
    replacement: &str,
    ass: bool,
    eol: &str,
) -> Result<String, String> {
    let mut spellings = HashMap::<char, Vec<&str>>::new();
    for (c, range) in changed {
        if matches!(c, '\n' | '\u{a0}') || range.len() != c.len_utf8() {
            spellings.entry(*c).or_default();
        }
    }
    // Count literal copies too, so "Б &#1041;" stays in that order.
    if !spellings.is_empty() {
        for (c, range) in changed.iter().rev() {
            if let Some(raw) = spellings.get_mut(c) {
                raw.push(&field[range.clone()]);
            }
        }
    }
    let mut encoded = String::with_capacity(replacement.len());
    for c in replacement.chars() {
        if let Some(raw) = spellings.get_mut(&c).and_then(Vec::pop)
            && !matches!(raw, "&" | "<" | ">")
        {
            encoded.push_str(raw);
            continue;
        }
        match c {
            '{' | '}' if ass => return Err("Используйте обычный текст без тегов ASS".into()),
            '\n' if ass => encoded.push_str(r"\N"),
            '\n' => encoded.push_str(eol),
            '&' if !ass => encoded.push_str("&amp;"),
            '<' if !ass => encoded.push_str("&lt;"),
            '>' if !ass => encoded.push_str("&gt;"),
            _ => encoded.push(c),
        }
    }
    Ok(encoded)
}

fn patch(
    field: &str,
    ass: bool,
    old: &str,
    new: &str,
    eol: &str,
) -> Result<(Range<usize>, String), String> {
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
    Ok((span, encode(field, changed, &new[start..end], ass, eol)?))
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
    let (mut before, ass, i, span) = {
        let source = normalize(Cow::Borrowed(&original));
        let mut spans = Vec::new();
        let (report, ass) = scan(&source, &mut |span| spans.push((spans.len(), span)))?;
        if index >= spans.len() {
            return Err("Реплика не найдена".into());
        }
        // Only one chronological rank is needed here. Break ties with the
        // original accepted ordinal, exactly as in the stable public sort.
        if !report.cues.is_sorted_by_key(|row| row.start_ms) {
            spans.select_nth_unstable_by_key(index, |&(n, _)| (report.cues[n].start_ms, n));
        }
        let (i, mut span) = spans.swap_remove(index);
        if report.cues[i].text != expected {
            return Err("Текст реплики уже изменился".into());
        }
        if source.len() != original.len() {
            span = physical(&original, span);
        }
        (report, ass, i, span)
    };
    // A new SRT line follows the timing line's local convention even in a
    // file assembled from multiple sources with different line endings.
    let prefix = &original[..span.start];
    let eol = if prefix.ends_with("\r\n") {
        "\r\n"
    } else if prefix.ends_with('\r') {
        "\r"
    } else {
        "\n"
    };
    let (range, encoded) = patch(&original[span.clone()], ass, expected, new, eol)?;
    let raw = write(
        data,
        &original,
        span.start + range.start..span.start + range.end,
        &encoded,
    )?;
    drop(original);
    // Compare in file order before sorting. This also verifies exact ties and
    // permits the original map and decoded buffers to be freed before rereading.
    let (after, after_ass) = scan(&normalize(decode(&raw)?), &mut |_| {})?;
    if ass != after_ass || before.skipped != after.skipped || before.cues.len() != after.cues.len()
    {
        return Err("Изменились границы реплик".into());
    }
    before.cues[i].text = new.into();
    if before.cues != after.cues {
        return Err("Правка влияет на роль, разметку или соседние реплики".into());
    }
    drop(before);
    Ok((raw, after.chronological()))
}
