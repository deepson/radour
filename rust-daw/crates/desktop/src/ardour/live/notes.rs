// SPDX-License-Identifier: GPL-3.0-or-later
//! Project annotations. Deserialize only on the owner thread. Preserve a new
//! or unrecognized document byte-for-byte, without making the session unusable.
use super::{Arc, AudioRegion, DawResult, Desk, Engine, Snapshot, State, Value, cues::Sheet, json};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use daw_lab_core::review::notes::{Book, Note, Target};
use daw_lab_core::review::picture::{FrameIndex, FrameMark, Position};
use daw_lab_core::review::{notes::TakeMark, transfer};
use sha2::{Digest, Sha256};

/// Current source coordinates, independent of the transport and UI visibility.
/// A hidden lane or an active recording must not erase a valid position.
#[derive(Clone, Copy)]
pub(super) enum Location<'a> {
    Text,
    Audio {
        start: u64,
        end: u64,
        track: Option<&'a str>,
    },
    Take(&'a AudioRegion, [u64; 2]),
    Cue {
        sheet: &'a Sheet,
        index: usize,
        changed: bool,
    },
    Frame(&'a FrameMark, Position),
}

pub(super) struct Document {
    pub book: Book,
    // Preserve original encodings and whitespace for compare-and-swap.
    data: Vec<String>,
}

impl Document {
    fn decode(rows: Vec<(String, String)>) -> Option<Self> {
        let mut data = Vec::new();
        let mut notes = Vec::new();
        for (id, body) in rows {
            let bytes = BASE64_STANDARD.decode(&body).ok()?;
            let note: Note = serde_json::from_slice(&bytes).ok()?;
            if note.id != id {
                return None;
            }
            notes.push(note);
            data.push(body);
        }
        Some(Self {
            book: Book::load(notes).ok()?,
            data,
        })
    }
    pub fn load(engine: &mut Engine, snap: &Snapshot) -> DawResult<Option<Arc<Self>>> {
        Ok(engine
            .review_read(&snap.version)?
            .and_then(Self::decode)
            .map(Arc::new))
    }
}
const UNAVAILABLE: &str = "Версия заметок не поддерживается. Исходные данные сохранены";
impl State {
    pub(super) fn note_token(&self) -> Option<String> {
        self.notes.as_ref()?;
        let snap = &self.snap;
        let s = &snap.session;
        let bytes = serde_json::to_vec(&(
            &s.uuid,
            &snap.version.instance,
            snap.version.revision,
            s.review_version,
            self.film.as_deref().map(|f| &f["key"]),
            s.rate,
            s.end,
            self.active_version(),
        ))
        .ok()?;
        Some(format!("{:x}", Sha256::digest(bytes)))
    }
    pub(super) fn frame_mark(&self, area: [u32; 4]) -> Option<FrameMark> {
        let s = &self.snap.session;
        FrameMark::at(self.film.as_deref()?, s.transport.sample, s.rate, area)
    }
    pub(super) fn mark_position(&self, mark: &FrameMark) -> Option<Position> {
        mark.locate(self.film.as_deref()?, self.snap.session.rate)
    }
    pub(super) fn take_mark(&self, id: &str, span: Option<[u64; 2]>) -> Option<TakeMark> {
        let r = self.regions.iter().find(|r| r.id == id)?;
        let origin = u64::try_from(r.start).ok()?;
        let length = u64::try_from(r.length).ok()?;
        let span = span.unwrap_or([origin, origin.checked_add(length)?]);
        TakeMark::new(
            &r.id,
            &self.shapes.get(id)?.sources,
            origin,
            r.offset.try_into().ok()?,
            length,
            span,
        )
    }
    pub(super) fn take_position(&self, mark: &TakeMark) -> Option<(&super::AudioRegion, [u64; 2])> {
        let r = self.regions.iter().find(|r| r.id == mark.region)?;
        let span = mark.locate(
            &r.id,
            &self.shapes.get(&r.id)?.sources,
            r.start.try_into().ok()?,
            r.offset.try_into().ok()?,
            r.length.try_into().ok()?,
        )?;
        Some((r, span))
    }
    pub(super) fn note_location<'a>(&'a self, n: &'a Note) -> Result<Location<'a>, &'static str> {
        self.note_location_with(n, None)
    }

    pub(super) fn note_location_with<'a>(
        &'a self,
        n: &'a Note,
        index: Option<&FrameIndex<'_>>,
    ) -> Result<Location<'a>, &'static str> {
        if n.rate != self.snap.session.rate && !matches!(n.target, Target::Text {}) {
            return Err(crate::tr("Частота сессии изменилась"));
        }
        self.target_location_with(&n.target, index)
    }

    pub(super) fn target_location<'a>(
        &'a self,
        target: &'a Target,
    ) -> Result<Location<'a>, &'static str> {
        self.target_location_with(target, None)
    }

    fn target_location_with<'a>(
        &'a self,
        target: &'a Target,
        index: Option<&FrameIndex<'_>>,
    ) -> Result<Location<'a>, &'static str> {
        match target {
            Target::Text {} => Ok(Location::Text),
            Target::Take { mark } => self
                .take_position(mark)
                .map(|(r, span)| Location::Take(r, span))
                .ok_or(crate::tr(
                    "Дубль отсутствует, заменён или отмеченный фрагмент обрезан",
                )),
            Target::Cue { mark } => {
                let sheet = self
                    .cues
                    .as_ref()
                    .ok_or(crate::tr("В сессии нет субтитров"))?;
                let (index, changed) = sheet.marked(mark).ok_or(crate::tr(
                    "Реплика скрыта фильтром или изменился документ субтитров",
                ))?;
                Ok(Location::Cue {
                    sheet,
                    index,
                    changed,
                })
            }
            Target::Frame { mark } => index
                .map_or_else(
                    || self.mark_position(mark),
                    |index| index.locate(mark, self.snap.session.rate),
                )
                .map(|pos| Location::Frame(mark, pos))
                .ok_or(crate::tr(
                    "Кадр отсутствует, повторяется или исходник изменён",
                )),
            Target::Audio { start, end, track } => {
                let session = &self.snap.session;
                if u64::try_from(session.end)
                    .ok()
                    .is_none_or(|limit| *end > limit)
                {
                    return Err(crate::tr("Диапазон выходит за границы сессии"));
                }
                if track
                    .as_ref()
                    .is_some_and(|id| !session.tracks.iter().any(|t| t.audio && &t.id == id))
                {
                    return Err(crate::tr("Исходная аудиодорожка недоступна"));
                }
                Ok(Location::Audio {
                    start: *start,
                    end: *end,
                    track: track.as_deref(),
                })
            }
        }
    }

    pub(super) fn copy_frame_note(&self, id: &str) -> DawResult<String> {
        let n = self
            .notes
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .book
            .notes()
            .iter()
            .find(|n| n.id == id)
            .ok_or(crate::tr("Замечание не найдено"))?;
        Ok(transfer::copy(
            n,
            self.film
                .as_deref()
                .ok_or(crate::tr("Нет связанного монтажа"))?,
            self.snap.session.rate,
        )?)
    }

    fn transferred(&self, packet: &str, film: &Value) -> DawResult<(Note, Position)> {
        let book = &self.notes.as_ref().ok_or(UNAVAILABLE)?.book;
        Ok(transfer::preview(
            packet,
            film,
            self.snap.session.rate,
            self.snap.version.revision,
            book,
        )?)
    }

    pub(super) fn preview_frame_note(&self, packet: &str) -> DawResult<(Note, Position)> {
        self.transferred(
            packet,
            self.film
                .as_deref()
                .ok_or(crate::tr("Нет связанного монтажа"))?,
        )
    }

    pub(super) fn note_list(&self, first: usize) -> DawResult<Value> {
        let rows = self.notes.as_ref().ok_or(UNAVAILABLE)?.book.notes();
        let items: Vec<_> = rows
            .iter()
            .skip(first)
            .take(16)
            .map(|n| {
                let mut item = json!(n);
                let location = self.note_location(n);
                item["available"] = json!(location.is_ok());
                // Keep the existing wire shape. Only dynamic targets have a position.
                match location {
                    Ok(Location::Take(r, [start, end])) => {
                        item["position"] = json!({"region":r.id,"track":r.track_id,"start":start,"end":end});
                    }
                    Ok(Location::Cue { sheet, index, changed }) => {
                        let (start, end, locate) = sheet.bounds(index);
                        item["position"] = json!({"index":index,"text_changed":changed,"start":start,"end":end,"locate":locate,"scope":sheet.scope});
                    }
                    Ok(Location::Frame(_, pos)) => item["position"] = json!(pos),
                    Err(_) if matches!(n.target, Target::Take { .. } | Target::Cue { .. } | Target::Frame { .. }) => {
                        item["position"] = Value::Null;
                    }
                    _ => {}
                }
                item
            })
            .collect();
        Ok(
            json!({"project":self.snap.session.uuid,"snapshot":self.active_version(),
            "rate":self.snap.session.rate,"revision":self.snap.version.revision,"token":self.note_token(),
            "total":rows.len(),"open":rows.iter().filter(|n|!n.resolved).count(),"items":items}),
        )
    }
}

impl Desk {
    pub(super) fn change_note(&mut self, change: Value) -> DawResult<String> {
        let s = &self.state;
        let snap = &s.snap;
        let transport = &snap.session.transport;
        if !transport.stopped
            || transport.adjusting
            || transport.record_enabled
            || transport.exporting()
            || s.punch.is_some()
            || s.pending_fader.is_some()
        {
            return Err(crate::tr("Остановите транспорт и завершите редактирование").into());
        }
        let doc = s.notes.as_deref().ok_or(UNAVAILABLE)?;
        if change["token"].as_str() != s.note_token().as_deref() {
            return Err(
                crate::tr("Сессия изменилась. Сверьте замечания и выделение заново").into(),
            );
        }
        let (next, before) = if let Some(payload) = change.get("packet") {
            let packet = payload.as_str().ok_or("packet")?;
            let preview = s.preview_frame_note(packet)?;
            if change["frame"] != preview.1.frame {
                return Err(crate::tr("Подтвердите кадр в текущем монтаже").into());
            }
            // Revalidate the actual media after the confirmation, off the UI thread.
            let (fresh, _) = self
                .movie
                .as_mut()
                .ok_or(crate::tr("Нет связанного монтажа"))?
                .call(&json!({"op":"conform","edit":"status","rate":snap.session.rate}))?;
            if s.transferred(packet, &fresh)? != preview {
                return Err(crate::tr("Монтаж изменился. Сверьте кадр заново").into());
            }
            (preview.0, "")
        } else if let Some(id) = change["id"].as_str() {
            let status = change["resolved"].as_bool().ok_or("resolved")?;
            let note = doc.book.resolve(id, status)?;
            let index = doc.book.index_of(id).ok_or("id")?;
            (note, doc.data[index].as_str())
        } else {
            let target = if let Some(id) = change.get("region") {
                let range = [
                    change["start"].as_u64().ok_or("start")?,
                    change["end"].as_u64().ok_or("end")?,
                ];
                Target::Take {
                    mark: s
                        .take_mark(id.as_str().ok_or("region")?, Some(range))
                        .ok_or(crate::tr("Выберите непустой участок внутри одного дубля"))?,
                }
            } else if let Some(token) = change.get("cue_token") {
                let c = s.cues.as_ref().ok_or(crate::tr("Нет субтитров"))?;
                let index = usize::try_from(change["index"].as_u64().ok_or("index")?)?;
                let current = c
                    .token(index, &snap.version.instance, snap.session.cue_version)
                    .ok_or(crate::tr("Сначала выберите встроенную реплику"))?;
                if token.as_str() != Some(current.as_str()) {
                    return Err(crate::tr(
                        "Реплика или выборка изменилась. Выберите строку заново",
                    )
                    .into());
                }
                Target::Cue {
                    mark: c.mark(index).ok_or(crate::tr("Нет ссылки на реплику"))?,
                }
            } else if let Some(area) = change.get("area") {
                let area = serde_json::from_value(area.clone())?;
                let mark = s
                    .frame_mark(area)
                    .ok_or(crate::tr("Недоступен исходный кадр или неверна область"))?;
                if change["frame"] != mark.original_frame {
                    return Err(crate::tr("Позиция изменилась. Выберите кадр заново").into());
                }
                // Validate the original again off the UI and audio threads.
                let (fresh, _) = self
                    .movie
                    .as_mut()
                    .ok_or(crate::tr("Откройте связанный монтаж"))?
                    .call(&json!({"op":"conform","edit":"status","rate":snap.session.rate}))?;
                if FrameMark::at(&fresh, transport.sample, snap.session.rate, area).as_ref()
                    != Some(&mark)
                {
                    return Err(crate::tr("Исходник изменился. Проверьте монтаж").into());
                }
                Target::Frame { mark }
            } else {
                let start = change["start"].as_u64().ok_or("start")?;
                let end = change["end"].as_u64().ok_or("end")?;
                let track = change["track"].as_str().ok_or("track")?;
                if start == 0 && end == 0 && track == "project" {
                    Target::Text {}
                } else {
                    Target::Audio {
                        start,
                        end,
                        track: (track != "project").then(|| track.to_string()),
                    }
                }
            };
            let note = doc.book.add(
                &snap.version.instance,
                snap.version.revision,
                snap.session.rate,
                change["text"].as_str().ok_or("text")?,
                target,
            )?;
            s.note_location(&note)?;
            (note, "")
        };
        let data = BASE64_STANDARD.encode(next.encode()?);
        let snap = self.engine.review_edit(
            &snap.version,
            json!({"id":next.id,"before":before,"after":data}),
        )?;
        self.changed = true;
        self.state.notes = Document::load(&mut self.engine, &snap)?;
        self.state.snap = snap;
        if !self
            .state
            .notes
            .as_ref()
            .is_some_and(|d| d.book.notes().contains(&next))
        {
            return Err(crate::tr("Не удалось подтвердить замечание").into());
        }
        Ok(crate::tr("Замечание сохранено в текущей редакции").to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::{BASE64_STANDARD, Document};
    use base64::Engine as _;
    use daw_lab_core::review::notes::{Book, Target};
    #[test]
    fn foreign_or_duplicate_documents_are_protected() {
        let n = Book::default()
            .add("a", 1, 48000, "test", Target::Text {})
            .unwrap();
        let row = (n.id.clone(), BASE64_STANDARD.encode(n.encode().unwrap()));
        assert!(Document::decode(vec![row.clone()]).is_some());
        assert!(Document::decode(vec![row.clone(), row.clone()]).is_none());
        assert!(Document::decode(vec![("a".repeat(32), row.1)]).is_none());
        assert!(Document::decode(vec![(n.id, BASE64_STANDARD.encode(b"{}"))]).is_none());
    }
}
