// SPDX-License-Identifier: GPL-3.0-or-later
//! Explicit handoff of one open picture note. Never open a second project or
//! read a path supplied in the handoff. IDs of media items are project-local.
use super::notes::{Book, MAX_NOTES, Note, Target};
use super::picture::{FrameMark, Position, clip_index};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_PACKET: usize = 4096;
const FORMAT: &str = "radour.frame/1";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    format: String,
    note: Note,
    framing: [u32; 5],
}

fn open_mark(note: &Note) -> Result<&FrameMark> {
    note.validate()?;
    match &note.target {
        Target::Frame { mark } if !note.resolved => Ok(mark),
        _ => Err("Выберите открытое замечание к кадру"),
    }
}

fn framing(clip: &Value) -> Result<[u32; 5]> {
    serde_json::from_value::<[u32; 5]>(clip["framing"].clone())
        .ok()
        .filter(|f| f[0..4].iter().all(|n| *n > 0) && f[4] <= 1)
        .ok_or("Нужно проверить кадрирование и эффекты вручную")
}

/// A copy is deliberately not a cross-document transaction. Both cuts keep
/// the same review ID but their resolution histories are independent.
pub fn copy(note: &Note, film: &Value, rate: u32) -> Result<String> {
    let mark = open_mark(note)?;
    let position = mark
        .locate(film, rate)
        .filter(|_| rate == note.rate)
        .ok_or("Кадр больше не доступен в исходном монтаже")?;
    let row = film["video"]
        .as_array()
        .and_then(|clips| clips.get(clip_index(clips, position.start)?))
        .ok_or("Вставка не найдена")?;
    let packet = Packet {
        format: FORMAT.into(),
        note: note.clone(),
        framing: framing(row)?,
    };
    serde_json::to_string(&packet)
        .ok()
        .filter(|s| s.len() <= MAX_PACKET)
        .ok_or("Не удалось скопировать замечание")
}

/// Resolve in a different project by checked media version and source ticks.
/// If a shot occurs twice, selection by order or a coincident item ID is unsafe.
pub fn preview(
    packet: &str,
    film: &Value,
    rate: u32,
    revision: u64,
    book: &Book,
) -> Result<(Note, Position)> {
    if packet.len() > MAX_PACKET {
        return Err("Слишком большой пакет замечания");
    }
    let Packet {
        format,
        note,
        framing: expected,
    } = serde_json::from_str(packet).map_err(|_| "Нужна скопированная заметка Radour к кадру")?;
    if format != FORMAT {
        return Err("Неизвестный формат заметки");
    }
    let mark = open_mark(&note)?;
    if book.notes().len() >= MAX_NOTES {
        return Err("В этом снимке уже 512 замечаний");
    }
    if book.notes().iter().any(|n| n.id == note.id) {
        return Err("Замечание уже есть в этом монтаже");
    }
    if film["ticks_per_second"] != mark.ticks_per_second || film["frame_ticks"] != mark.frame_ticks
    {
        return Err("Не совпадает кадровая сетка монтажей");
    }
    let mut found = None;
    for row in film["video"].as_array().ok_or("Нет связанного монтажа")? {
        if row["media_revision"].as_str() != Some(&mark.media_revision) {
            continue;
        }
        let start = row["in_ticks"].as_u64().ok_or("Нет начала исходника")?;
        let duration = row["duration_ticks"].as_u64().ok_or("Нет длины вставки")?;
        if mark
            .source_ticks
            .checked_sub(start)
            .is_some_and(|d| d < duration)
            && found.replace(row).is_some()
        {
            return Err("Кадр используется несколько раз. Укажите вставку вручную");
        }
    }
    let row = found.ok_or("В монтаже нет этого кадра исходной версии")?;
    if framing(row)? != expected {
        return Err("Кадрирование отличается. Проверьте область вручную");
    }
    let mut local = mark.clone();
    local.source = row["source"].as_u64().ok_or("Нет номера источника")?;
    let p = local
        .locate(film, rate)
        .ok_or("Кадр не совпал с границей на монтаже")?;
    local.original_frame = p.frame;
    local.original_insert = p.insert;
    let next = Note {
        target: Target::Frame { mark: local },
        rate,
        revision,
        ..note
    };
    next.validate()?;
    Ok((next, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cut(rate: u32, skip: u32) -> Value {
        let n = 120 - skip;
        let size = n * (rate / 60);
        json!({"ticks_per_second":60000,"frame_ticks":1000,"rate":rate,"end":size,
            "video":[{"id":11+skip,"source":3+skip,"start":0,"end":size,"ticks":0,
            "duration_ticks":n*1000,"in_ticks":skip*1000,"media_revision":"1".repeat(64),
            "framing":[1920,1080,1,1,0]}]})
    }

    fn note() -> Note {
        let film = cut(48000, 0);
        let mark = FrameMark::at(&film, 80_123, 48000, [1, 2, 300_000, 400_000]).unwrap();
        Book::default()
            .add("a", 9, 48000, "Проверить переход", Target::Frame { mark })
            .unwrap()
    }

    #[test]
    fn copied_note_keeps_id_and_area_not_timeline_or_status_history() {
        let n = note();
        let data = copy(&n, &cut(48000, 0), 48000).unwrap();
        let film = cut(44100, 54);
        let (linked, pos) = preview(&data, &film, 44100, 10, &Book::default()).unwrap();
        assert_eq!(
            (pos.frame, pos.insert, pos.start, pos.end),
            (46, 65, 33810, 34545)
        );
        assert_eq!((linked.rate, linked.revision), (44100, 10));
        assert_eq!(n.id, linked.id);
        let mark = open_mark(&linked).unwrap();
        assert_eq!(
            (mark.source, mark.source_ticks, mark.original_frame),
            (57, 100000, 46)
        );
        assert_eq!(mark.area, open_mark(&n).unwrap().area);
        let book = Book::load([linked]).unwrap();
        assert!(preview(&data, &film, 44100, 11, &book).is_err());
        assert!(book.resolve(&n.id, true).unwrap().resolved);
        assert!(!n.resolved);
    }

    #[test]
    fn transfer_uses_the_right_side_of_a_split_and_never_the_replacement() {
        let n = note();
        let data = copy(&n, &cut(48000, 0), 48000).unwrap();
        let mut target = cut(44100, 54);
        // Source frame 100 begins exactly at the join. Splitting assigns
        // a new insert ID, while the two halves still share a media item.
        let mut right = target["video"][0].clone();
        right["id"] = json!(91);
        right["start"] = json!(33810);
        right["ticks"] = json!(46000);
        right["in_ticks"] = json!(100000);
        right["duration_ticks"] = json!(20000);
        target["video"][0]["end"] = json!(33810);
        target["video"][0]["duration_ticks"] = json!(46000);
        target["video"].as_array_mut().unwrap().push(right);

        let apply = |film: &Value| preview(&data, film, 44100, 10, &Book::default());
        let (linked, pos) = apply(&target).unwrap();
        assert_eq!(
            (pos.insert, pos.frame, pos.start, pos.end),
            (91, 46, 33810, 34545)
        );
        let mark = open_mark(&linked).unwrap();
        let original = target.clone();
        target["video"][1]["media_revision"] = json!("2".repeat(64));
        assert!(mark.locate(&target, 44100).is_none());
        assert!(apply(&target).is_err());
        target["video"].as_array_mut().unwrap().pop();
        target["end"] = json!(33810);
        assert!(mark.locate(&target, 44100).is_none());
        assert!(apply(&target).is_err());
        assert_eq!(apply(&original).unwrap(), (linked, pos));
    }

    #[test]
    fn open_list_uses_the_current_cut_after_transfer_split_move_and_undo() {
        use super::super::notes::NoteList;
        let original = note();
        let data = copy(&original, &cut(48000, 0), 48000).unwrap();
        let target = cut(44100, 54);
        let empty = Book::default();
        let (linked, at) = preview(&data, &target, 44100, 10, &empty).unwrap();
        assert_eq!(at.frame, 46);
        let mut closed = linked.clone();
        closed.id = "b".repeat(32);
        closed.resolved = true;
        let text = empty.add("a", 11, 44100, "Текст", Target::Text {}).unwrap();
        let rows = [text, closed, linked];
        let list = NoteList::new(&rows, &rows[0].id, false);

        // The right-hand piece now runs first. The same source frame
        // belongs to a new insert at zero, not to the old output time.
        let piece = |id, source: u64, first: u64, n: u64| {
            json!({
                "id":id, "source":57, "media_revision":"1".repeat(64),
                "start":first*735, "end":(first+n)*735, "ticks":first*1000,
                "in_ticks":source*1000, "duration_ticks":n*1000
            })
        };
        let mut moved = target.clone();
        moved["video"] = json!([piece(91, 100, 0, 20), piece(65, 54, 20, 46)]);
        let locate = |film: &Value, n: &Note| match &n.target {
            Target::Frame { mark } => mark.locate(film, n.rate),
            _ => None,
        };
        let linked_note = |film: &Value| list.find_open(true, |n| locate(film, n).is_some());
        assert_eq!(linked_note(&moved), Some(&rows[2]));
        let p = locate(&moved, &rows[2]).unwrap();
        assert_eq!((p.insert, p.frame, p.start, p.end), (91, 0, 0, 735));
        assert_eq!(rows[2].id, original.id);
        let mut lost = moved.clone();
        lost["video"][0]["media_revision"] = json!("2".repeat(64));
        assert_eq!(linked_note(&lost), None);
        let missing = list.find_open(false, |n| {
            matches!(n.target, Target::Frame { .. }) && locate(&lost, n).is_none()
        });
        assert_eq!(missing, Some(&rows[2]));
        assert_eq!(linked_note(&target), Some(&rows[2]));
        assert_eq!(locate(&target, &rows[2]), Some(at));
    }

    #[test]
    fn reject_a_target_when_the_cursor_would_display_another_source() {
        let n = note();
        let data = copy(&n, &cut(48000, 0), 48000).unwrap();
        let mut target = cut(44100, 54);
        // Inconsistent summary: the old row still claims the marked frame,
        // but the current timeline switches to another item at that sample.
        let mut replacement = target["video"][0].clone();
        replacement["id"] = json!(99);
        replacement["source"] = json!(777);
        replacement["media_revision"] = json!("2".repeat(64));
        replacement["start"] = json!(33810);
        replacement["ticks"] = json!(46000);
        replacement["duration_ticks"] = json!(20000);
        target["video"].as_array_mut().unwrap().push(replacement);
        let visible = crate::review::picture::picture(&target, 33810, 44100).unwrap();
        assert_eq!(visible["source"], 777);
        assert!(preview(&data, &target, 44100, 10, &Book::default()).is_err());
        // A conflict restricted to the last sample is unsafe too.
        target["video"][1]["start"] = json!(34544);
        target["video"][1]["ticks"] = json!(46999);
        target["video"][1]["duration_ticks"] = json!(19001);
        assert!(preview(&data, &target, 44100, 10, &Book::default()).is_err());
    }

    #[test]
    fn no_guessing_crops_versions_ambiguous_clips_or_malformed_payload() {
        let n = note();
        let source = cut(48000, 0);
        let data = copy(&n, &source, 48000).unwrap();
        let apply = |s: &str, film: &Value| preview(s, film, 48000, 12, &Book::default());
        let target = cut(48000, 23);
        assert!(apply(&data, &target).is_ok());
        assert!(apply(&data, &cut(48000, 101)).is_err());
        assert!(apply(&"a".repeat(MAX_PACKET + 1), &target).is_err());
        for (k, v) in [
            ("framing", json!([1080, 1920, 1, 1, 0])),
            ("framing", Value::Null),
            ("media_revision", json!("2".repeat(64))),
            ("ticks", json!(1)),
        ] {
            let mut film = target.clone();
            film["video"][0][k] = v;
            assert!(apply(&data, &film).is_err());
        }
        let mut bad = target.clone();
        let mut second = target["video"][0].clone();
        second["source"] = json!(999);
        bad["video"].as_array_mut().unwrap().push(second);
        assert!(apply(&data, &bad).is_err());
        let mut packet: Value = serde_json::from_str(&data).unwrap();
        packet["note"]["resolved"] = json!(true);
        assert!(apply(&packet.to_string(), &target).is_err());
        packet["note"]["resolved"] = json!(false);
        packet["path"] = json!("extra");
        assert!(apply(&packet.to_string(), &target).is_err());
    }
}
