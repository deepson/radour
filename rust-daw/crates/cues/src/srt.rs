// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{Cue, MAX_TEXT, Report, markup, timestamp};

pub(super) fn timing(line: &str) -> Option<(i64, i64)> {
    let (a, b) = line.split_once("-->")?;
    Some((
        timestamp(a)?,
        timestamp(b.split_ascii_whitespace().next()?)?,
    ))
}

// SRT has no speaker field. Keep a visible "Name: ..." prefix intact in the
// dialogue even when we can also offer it to the speaker filter.
fn speaker<'a>(raw: &'a str, text: &'a str) -> &'a str {
    if let Some((actor, _)) = raw
        .trim_start()
        .strip_prefix("<v ")
        .and_then(|s| s.split_once('>'))
    {
        return actor.trim();
    }
    let Some((label, rest)) = text.split_once(':') else {
        return "";
    };
    let label = label.trim_start_matches(['-', '—', '–']).trim();
    if rest.starts_with(char::is_whitespace)
        && label.len() <= 256
        && label.chars().any(char::is_alphabetic)
        && label
            .chars()
            .all(|c| c.is_alphanumeric() || " ._-'’".contains(c))
    {
        label
    } else {
        ""
    }
}

fn sequence(line: &str) -> bool {
    !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn parse(
    source: &str,
    report: &mut Report,
    record: &mut impl FnMut(std::ops::Range<usize>),
) -> Result<(), String> {
    let mut lines = source.lines().enumerate().peekable();
    while let Some((mut i, mut line)) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        if sequence(line.trim())
            && let Some((j, next)) = lines.next_if(|(_, s)| !s.trim().is_empty())
        {
            (i, line) = (j, next);
        }
        let times = timing(line);
        let mut raw = String::new();
        let mut truncated = false;
        let mut first = None;
        let mut end = 0;
        while let Some(&(_, body)) = lines.peek() {
            if body.trim().is_empty() || timing(body).is_some() {
                break;
            }
            // Recover from a missing separator without stealing the next ID.
            if sequence(body.trim())
                && lines
                    .clone()
                    .nth(1)
                    .is_some_and(|(_, s)| timing(s).is_some())
            {
                break;
            }
            lines.next();
            if raw.len() + body.len() + 1 > MAX_TEXT {
                truncated = true;
            }
            if times.is_some() && !truncated {
                let start = body.as_ptr() as usize - source.as_ptr() as usize;
                first.get_or_insert(start);
                end = start + body.len();
                raw.push_str(body);
                raw.push('\n');
            }
        }
        let cue = times.filter(|_| !truncated).map(|(start_ms, end_ms)| {
            let text = markup::plain(&raw, false);
            Cue {
                start_ms,
                end_ms,
                actor: speaker(&raw, &text).into(),
                text,
            }
        });
        let before = report.cues.len();
        report.push(i + 1, cue)?;
        if report.cues.len() != before {
            record(first.ok_or("Нет текста реплики")?..end);
        }
    }
    Ok(())
}
