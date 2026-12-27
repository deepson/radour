// SPDX-License-Identifier: GPL-3.0-or-later
//! VIDEO-05. Plain dialogue log for external subtitles. All times are in
//! milliseconds relative to the movie. Run outside the audio callback.

mod ass;
mod edit;
pub use edit::replace_text;
mod ffi;
mod markup;
mod srt;

use regex::RegexBuilder;
use std::borrow::Cow;

pub const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_CUES: usize = 100_000;
pub const MAX_PATTERN: usize = 4096;
const MAX_ACTOR: usize = 4096;
const MAX_TEXT: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub actor: String,
    pub text: String,
}

#[derive(Default, Debug)]
pub struct Report {
    pub cues: Vec<Cue>,
    pub skipped: usize,
    /// One-based line number in the decoded source.
    pub first_bad_line: Option<usize>,
}

impl Report {
    fn chronological(mut self) -> Self {
        self.cues.sort_by_key(|cue| cue.start_ms);
        self
    }

    fn push(&mut self, line: usize, cue: Option<Cue>) -> Result<(), String> {
        if let Some(cue) = cue
            .filter(|c| c.start_ms < c.end_ms && !c.text.is_empty() && c.actor.len() <= MAX_ACTOR)
        {
            if self.cues.len() >= MAX_CUES {
                return Err(format!("В файле больше {MAX_CUES} реплик"));
            }
            self.cues.push(cue);
        } else {
            self.first_bad_line.get_or_insert(line);
            self.skipped += 1;
        }
        Ok(())
    }

    pub fn warning(&self) -> String {
        match self.first_bad_line {
            Some(line) => format!(
                "Пропущено реплик — {}. Первая ошибка в строке {line}.",
                self.skipped
            ),
            None => String::new(),
        }
    }
}

fn decode(data: &[u8]) -> Result<Cow<'_, str>, String> {
    if data.len() > MAX_BYTES {
        return Err("Размер файла субтитров превышает 32 МиБ".into());
    }
    let text = if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        let (bytes, remainder) = data[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("Обрыв файла UTF-16".into());
        }
        let read = if data[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let units = bytes.iter().copied().map(read);
        Cow::Owned(
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| "Ошибка кодировки UTF-16")?,
        )
    } else {
        Cow::Borrowed(
            std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
                .map_err(|_| "Сохраните файл в UTF-8 или UTF-16 с BOM")?,
        )
    };
    if text.contains('\0') {
        return Err("Нулевой символ в тексте субтитров".into());
    }
    Ok(text)
}

fn normalize(text: Cow<'_, str>) -> Cow<'_, str> {
    let Some((head, rest)) = text.split_once('\r') else {
        return text;
    };
    let mut normalized = String::with_capacity(text.len());
    normalized.push_str(head);
    for line in rest.split('\r') {
        // Keep a following LF once. Insert one for a standalone CR.
        if !line.starts_with('\n') {
            normalized.push('\n');
        }
        normalized.push_str(line);
    }
    Cow::Owned(normalized)
}

// Integer arithmetic preserves millisecond and centisecond precision.
fn timestamp(value: &str) -> Option<i64> {
    fn number(part: &str, width: std::ops::RangeInclusive<usize>) -> Option<i64> {
        (width.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())?
    }
    let (h, rest) = value.trim().split_once(':')?;
    let (m, rest) = rest.split_once(':')?;
    let (s, fraction) = rest.split_once([',', '.'])?;
    let h = number(h, 1..=4)?;
    let m = number(m, 2..=2)?;
    let s = number(s, 2..=2)?;
    let ms = number(fraction, 1..=3)? * 10_i64.pow(3 - fraction.len() as u32);
    (m < 60 && s < 60).then_some(((h * 60 + m) * 60 + s) * 1000 + ms)
}

/// Retain overlaps, including exact duplicates. Ties are in file order.
pub fn parse(data: &[u8]) -> Result<Report, String> {
    let source = normalize(decode(data)?);
    let (report, _) = scan(&source, &mut |_| {})?;
    Ok(report.chronological())
}

// The edit path also collects the decoded byte span of each accepted cue
// before sorting. The normal read path does not allocate a source map.
fn scan(
    source: &str,
    record: &mut impl FnMut(std::ops::Range<usize>),
) -> Result<(Report, bool), String> {
    let mut report = Report::default();
    let is_ass = source
        .lines()
        .map(str::trim)
        .find_map(|line| {
            if line.eq_ignore_ascii_case("[Events]") || line.eq_ignore_ascii_case("[Script Info]") {
                Some(true)
            } else if srt::timing(line).is_some() {
                Some(false)
            } else {
                None
            }
        })
        .unwrap_or(false);
    if is_ass {
        ass::parse(source, &mut report, record)?;
    } else {
        srt::parse(source, &mut report, record)?;
    }
    if report.cues.is_empty() {
        return Err(
            format!("Не найдено реплик SRT, ASS или SSA. {}", report.warning())
                .trim_end()
                .into(),
        );
    }
    Ok((report, is_ass))
}

/// Anchor a literal actor selected from the role list, including regex punctuation.
pub fn actor_pattern(actor: &str) -> String {
    format!("^{}$", regex::escape(actor))
}

// Only accept the exact spelling generated by actor_pattern. User regex
// (including classes, character escapes and flags) still goes to RegexBuilder.
fn literal_actor(pattern: &str) -> Option<String> {
    let literal = pattern.strip_prefix('^')?.strip_suffix('$')?;
    let mut name = String::with_capacity(literal.len());
    let mut chars = literal.chars();
    while let Some(c) = chars.next() {
        name.push(if c == '\\' { chars.next()? } else { c });
    }
    (regex::escape(&name) == literal).then_some(name)
}

/// Unicode regex against the actor field only. At most one is_match per
/// row, never find_iter. For a fixed pattern the search is linear in input.
pub fn filter(pattern: &str, actors: &[&str]) -> Result<Vec<usize>, String> {
    if pattern.len() > MAX_PATTERN {
        return Err(format!(
            "Размер регулярного выражения превышает {MAX_PATTERN} байт"
        ));
    }
    if actors.len() > MAX_CUES {
        return Err(format!("В списке больше {MAX_CUES} реплик"));
    }
    if actors.iter().any(|actor| actor.len() > MAX_ACTOR) {
        return Err("Слишком длинное имя".into());
    }
    if pattern.is_empty() {
        return Ok((0..actors.len()).collect());
    }
    if pattern == "^$" {
        return Ok((0..actors.len())
            .filter(|&i| actors[i].is_empty())
            .collect());
    }
    if let Some(name) = literal_actor(pattern) {
        return Ok((0..actors.len()).filter(|&i| actors[i] == name).collect());
    }
    let regex = RegexBuilder::new(pattern)
        .size_limit(2 * 1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map_err(|e| {
            // Report the reason without echoing a long user pattern into a GTK label.
            let message = e.to_string();
            let reason = message.lines().last().unwrap_or_default();
            format!(
                "Ошибка регулярного выражения. {}",
                reason.trim_start_matches("error: ")
            )
        })?;
    Ok(matching_rows(actors, |actor| regex.is_match(actor)))
}

// The C bridge supplies the full cast in cue order. Reuse decisions for a
// two-person dialogue without copying names or retaining user data.
// On a third spelling, switch to a direct scan including the current row.
fn matching_rows(actors: &[&str], mut accepts: impl FnMut(&str) -> bool) -> Vec<usize> {
    let mut cache = [("", false); 2];
    let mut used = 0;
    let mut matches = Vec::new();
    for (i, &actor) in actors.iter().enumerate() {
        let hit = if let Some((_, hit)) = cache[..used].iter().find(|r| r.0 == actor) {
            *hit
        } else if used == cache.len() {
            for (n, &name) in actors.iter().enumerate().skip(i) {
                if accepts(name) {
                    matches.push(n);
                }
            }
            break;
        } else {
            let hit = accepts(actor);
            cache[used] = (actor, hit);
            used += 1;
            hit
        };
        if hit {
            matches.push(i);
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::{MAX_CUES, matching_rows};

    #[test]
    fn small_cast_search_tests_each_spelling_once_without_dropping_duplicates() {
        let roles = ["Анна", "анна", "Анна"];
        let actors: Vec<_> = roles.iter().copied().cycle().take(MAX_CUES).collect();
        let mut calls = 0;
        let hits = matching_rows(&actors, |name| {
            calls += 1;
            name == "Анна"
        });
        assert_eq!(calls, 2);
        assert!(
            hits.into_iter()
                .eq((0..MAX_CUES).filter(|&i| actors[i] == "Анна"))
        );
    }
}
