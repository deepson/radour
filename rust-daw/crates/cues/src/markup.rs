// SPDX-License-Identifier: GPL-3.0-or-later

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

pub(super) fn plain(source: &str, ass: bool) -> String {
    let mut text = String::new();
    visit(source, ass, |c, _| text.push(c));
    text.trim().to_owned()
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
            && let Some((tag, tail)) = enclosed(source, '<', '>')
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
            && let Some((name, tail)) = enclosed(source, '&', ';')
            && let Some(value) = entity(name)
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
