// SPDX-License-Identifier: GPL-3.0-or-later

// A '>' inside a quoted attribute is not a tag boundary. Only quotes
// following '=' open a value (voice names can contain apostrophes).
// Stop at the next possible tag even inside an unterminated value. This
// bounds rescanning on malformed input while allowing e.g. title="1 < 2".
fn html(source: &str) -> Option<(&str, &str)> {
    let starts_tag = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
    let body = source.strip_prefix('<').filter(|s| starts_tag(s))?;
    let mut quote = None;
    let mut after_equals = false;
    for (i, b) in body.bytes().enumerate() {
        if b == b'<' && (quote.is_none() || starts_tag(&body[i + 1..])) {
            return None;
        }
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'>' {
            return Some((&body[..i], &body[i + 1..]));
        } else if !b.is_ascii_whitespace() {
            if after_equals && matches!(b, b'\'' | b'"') {
                quote = Some(b);
            }
            after_equals = b == b'=';
        }
    }
    None
}

fn html_tag(tag: &str) -> Option<&'static str> {
    if tag.starts_with(char::is_whitespace) {
        return None;
    }
    let name = tag.trim_matches('/').split_ascii_whitespace().next()?;
    match name.to_ascii_lowercase().as_str() {
        "br" => Some("\n"),
        "i" | "b" | "s" | "u" | "font" | "v" | "span" | "strong" | "em" => Some(""),
        _ => None,
    }
}

// Only leading formatting may precede the voice. A later <v> in a
// conversation must not attribute the whole cue to the second speaker.
pub(super) fn voice(mut source: &str) -> Option<String> {
    loop {
        source = source.trim_start();
        if let Some((ch, tail)) = escaped(source)
            && ch.is_whitespace()
        {
            source = tail;
            continue;
        }
        if source.starts_with("{\\") {
            source = enclosed(source, '{', '}')?.1;
            continue;
        }
        let (tag, tail) = html(source)?;
        if !html_tag(tag)?.is_empty() {
            return None;
        }
        if let Some((name, actor)) = tag.split_once(char::is_whitespace)
            && name.eq_ignore_ascii_case("v")
        {
            return Some(voice_name(actor.trim()));
        }
        source = tail;
    }
}

// An annotation is a name, not a second run of subtitle markup. Decode
// once, leaving unknown references and encoded controls literal. A Name
// column in ASS is already literal and never passes through this path.
fn voice_name(mut raw: &str) -> String {
    if !raw.contains('&') || raw.len() > crate::MAX_ACTOR {
        return raw.to_owned();
    }
    let mut name = String::with_capacity(raw.len());
    while let Some(i) = raw.find('&') {
        name.push_str(&raw[..i]);
        raw = &raw[i..];
        if let Some((ch, tail)) = escaped(raw)
            && !ch.is_control()
        {
            name.push(ch);
            raw = tail;
        } else {
            name.push('&');
            raw = &raw[1..];
        }
    }
    name.push_str(raw);
    trimmed(name)
}

fn escaped(source: &str) -> Option<(char, &str)> {
    let (name, tail) = enclosed(source, '&', ';')?;
    Some((entity(name)?, tail))
}

fn entity(source: &str) -> Option<char> {
    let ch = match source {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "apos" => '\'',
        "quot" => '"',
        "nbsp" => '\u{a0}',
        _ => {
            let number = source.strip_prefix('#')?;
            let n = if let Some(hex) = number.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                number.parse().ok()?
            };
            char::from_u32(n)?
        }
    };
    (ch != '\0').then_some(ch)
}

// Stop at the next opening delimiter too. An unclosed tag must not rescan
// the whole line on every '<' or '{'.
fn enclosed(source: &str, open: char, close: char) -> Option<(&str, &str)> {
    let body = source.strip_prefix(open)?;
    let end = body.find([open, close])?;
    Some((&body[..end], body[end..].strip_prefix(close)?))
}

fn trimmed(text: String) -> String {
    let visible = text.trim();
    if visible.len() == text.len() {
        text
    } else {
        visible.to_owned()
    }
}

pub(super) fn plain(source: &str, ass: bool) -> String {
    let mut text = String::new();
    visit(source, ass, |c, _| text.push(c));
    trimmed(text)
}

// Only visible characters produce spans. Tags and vector drawings are gaps;
// escaped entities and hard line breaks each own their entire spelling.
pub(super) fn visit(
    mut source: &str,
    ass: bool,
    mut emit: impl FnMut(char, std::ops::Range<usize>),
) {
    let total = source.len();
    let mut drawing = false;
    while let Some(c) = source.chars().next() {
        let start = total - source.len();
        // The editor visits the physical field to retain mixed line endings.
        if c == '\r' {
            source = source.strip_prefix("\r\n").unwrap_or(&source[1..]);
            emit('\n', start..total - source.len());
            continue;
        }
        if c == '{'
            && (ass || source.starts_with("{\\"))
            && let Some((block, tail)) = enclosed(source, '{', '}')
        {
            if ass {
                for tag in block.split('\\').skip(1) {
                    if let Some(mode) = tag
                        .strip_prefix('p')
                        .and_then(|s| s.trim().parse::<u32>().ok())
                    {
                        drawing = mode > 0;
                    } else if tag.starts_with('r') {
                        drawing = false;
                    }
                }
            }
            source = tail;
            continue;
        }
        if !ass
            && c == '<'
            && let Some((tag, tail)) = html(source)
            && let Some(replacement) = html_tag(tag)
        {
            for ch in replacement.chars() {
                emit(ch, start..total - tail.len());
            }
            source = tail;
            continue;
        }
        if !ass
            && c == '&'
            && let Some((value, tail)) = escaped(source)
        {
            emit(value, start..total - tail.len());
            source = tail;
            continue;
        }
        source = &source[c.len_utf8()..];
        if drawing {
            continue;
        }
        let rendered = if ass && c == '\\' {
            let next = match source.as_bytes().first() {
                Some(b'n' | b'N') => Some('\n'),
                Some(b'h') => Some('\u{a0}'),
                _ => None,
            };
            if let Some(ch) = next {
                source = &source[1..];
                ch
            } else {
                c
            }
        } else {
            c
        };
        emit(rendered, start..total - source.len());
    }
}
