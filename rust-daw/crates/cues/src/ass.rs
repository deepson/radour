// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{Cue, MAX_ACTOR, MAX_TEXT, Report, markup, timestamp};

const MAX_FIELDS: usize = 64;
const STANDARD: Columns = Columns {
    start: 1,
    end: 2,
    actor: Some(4),
    text: 9,
    count: 10,
};

struct Columns {
    start: usize,
    end: usize,
    actor: Option<usize>,
    text: usize,
    count: usize,
}

impl Columns {
    fn read(value: &str) -> Option<Self> {
        let (mut start, mut end, mut actor, mut text) = (None, None, None, None);
        let mut count = 0;
        for (i, field) in value.split(',').enumerate() {
            count += 1;
            if count > MAX_FIELDS {
                return None;
            }
            let target = match field.trim().to_ascii_lowercase().as_str() {
                "start" => &mut start,
                "end" => &mut end,
                "actor" | "name" => &mut actor,
                "text" => &mut text,
                _ => continue,
            };
            if target.replace(i).is_some() {
                return None;
            }
        }
        Some(Self {
            start: start?,
            end: end?,
            actor,
            text: text?,
            count,
        })
    }

    fn dialogue<'a>(&self, mut rest: &'a str) -> Option<(Cue, &'a str)> {
        // Only Text may contain arbitrary commas. Anchor the other columns
        // at the two ends even if Text isn't the last column.
        let mut fields = [""; MAX_FIELDS];
        for field in &mut fields[..self.text] {
            (*field, rest) = rest.split_once(',')?;
        }
        for field in fields[self.text + 1..self.count].iter_mut().rev() {
            (rest, *field) = rest.rsplit_once(',')?;
        }
        let actor = self.actor.map_or("", |i| fields[i].trim());
        if rest.len() > MAX_TEXT || actor.len() > MAX_ACTOR {
            return None;
        }
        Some((
            Cue {
                start_ms: timestamp(fields[self.start])?,
                end_ms: timestamp(fields[self.end])?,
                actor: actor.into(),
                text: markup::plain(rest, true),
            },
            rest,
        ))
    }
}

pub(super) fn parse(
    source: &str,
    report: &mut Report,
    record: &mut impl FnMut(std::ops::Range<usize>),
) -> Result<(), String> {
    let mut events = false;
    let mut columns = Some(STANDARD);
    for (i, line) in source.lines().enumerate() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            events = line.eq_ignore_ascii_case("[Events]");
            columns = Some(STANDARD);
            continue;
        }
        if !events {
            continue;
        }
        let kind = line.split([':', ' ', '\t']).next().unwrap_or_default();
        let value = line[kind.len()..].trim_start().strip_prefix(':');
        if kind.eq_ignore_ascii_case("Format") {
            columns = value.and_then(Columns::read);
        } else if kind.eq_ignore_ascii_case("Dialogue") {
            let cue = columns.as_ref().zip(value).and_then(|(c, v)| c.dialogue(v));
            let before = report.cues.len();
            let (cue, field) = cue.map_or((None, ""), |(c, f)| (Some(c), f));
            report.push(i + 1, cue)?;
            if report.cues.len() != before {
                // Both slices belong to source, including custom Format order.
                let start = field.as_ptr() as usize - source.as_ptr() as usize;
                record(start..start + field.len());
            }
        }
    }
    Ok(())
}
