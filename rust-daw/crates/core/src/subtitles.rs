//! Small UTF-8 SRT importer. Styling/ASS belong to a future libass worker.
use crate::{Cue, frame_at_ms};
fn time(s: &str) -> Option<u64> {
    let s = s.trim().replace('.', ",");
    let (t, ms) = s.split_once(',')?;
    if ms.len() != 3 {
        return None;
    }
    let mut v = t.split(':');
    let h: u64 = v.next()?.parse().ok()?;
    let m: u64 = v.next()?.parse().ok()?;
    let sec: u64 = v.next()?.parse().ok()?;
    let ms: u64 = ms.parse().ok()?;
    if v.next().is_some() || h > 999 || m >= 60 || sec >= 60 || ms >= 1000 {
        return None;
    }
    Some(((h * 60 + m) * 60 + sec) * 1000 + ms)
}
pub fn parse(input: &str, rate: u32, length: u64) -> Result<Vec<Cue>, String> {
    let mut cues = Vec::new();
    let normalized = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut lines = normalized.lines().peekable();
    while let Some(line) = lines.next() {
        if line.trim().is_empty() {
            continue;
        }
        let err = || {
            format!(
                "Некорректная запись SRT около «{}»",
                line.chars().take(50).collect::<String>()
            )
        };
        let line = if line.trim().parse::<usize>().is_ok() {
            lines.next().ok_or_else(err)?
        } else {
            line
        };
        let (a, b) = line.split_once("-->").ok_or_else(err)?;
        let start = frame_at_ms(time(a).ok_or_else(err)?, rate);
        let end = frame_at_ms(
            time(b.split_whitespace().next().ok_or_else(err)?).ok_or_else(err)?,
            rate,
        );
        let text = lines
            .by_ref()
            .take_while(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() || start >= end {
            return Err(err());
        }
        if start < length {
            cues.push(Cue {
                start,
                end: end.min(length),
                text,
            })
        }
        if cues.len() > 10000 {
            return Err("Предел прототипа — 10 000 реплик".into());
        }
    }
    if cues.is_empty() {
        return Err("В пределах аудио нет реплик".into());
    }
    cues.sort_by_key(|s| s.start);
    Ok(cues)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bom_overlap() {
        let cues=parse("\u{feff}1\r\n00:00:00,000 --> 00:00:02,100\r\nОдин\r\nДва\r\n\r\n2\n00:00:01,000 --> 00:00:03,000\nТри",48000,110000).unwrap();
        assert_eq!(cues[0].text, "Один\nДва");
        assert_eq!(cues.iter().filter(|c| c.contains(48000)).count(), 2);
        assert!(!cues[0].contains(100800));
        assert_eq!(cues[1].end, 110000)
    }
    #[test]
    fn invalid_times() {
        for s in [
            "1\n00:00:01,000 --> 00:00:00,000\nBad",
            "00:63:07,100 --> 00:64:07,100\nA",
            "",
        ] {
            assert!(parse(s, 48000, 48000).is_err())
        }
    }
}
