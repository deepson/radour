// SPDX-License-Identifier: GPL-3.0-or-later
//! Annotation data with no transport or file handles. Audio marks are fixed
//! to session samples. A text note has no artificial zero-length range.
//! The XML adapter owns storage. Never store an absolute path or a chat log.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_NOTES: usize = 512;
pub const MAX_BYTES: usize = 3840;

/// The source ordinal is in the original, unfiltered embedded sheet.
/// Text replacements keep that order. Never use a filtered GUI row as an ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueMark {
    pub source: u32,
    pub identity: String,
    pub wording: String,
}

impl CueMark {
    pub fn valid(&self) -> bool {
        self.source < 100_000 && valid_id(&self.identity) && valid_id(&self.wording)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Take {
        mark: TakeMark,
    },
    Text {},
    Cue {
        mark: CueMark,
    },
    Frame {
        mark: super::picture::FrameMark,
    },
    Audio {
        start: u64,
        end: u64,
        track: Option<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub id: String,
    pub text: String,
    pub target: Target,
    pub revision: u64,
    pub resolved: bool,
    pub rate: u32,
}
fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
/// Stable source samples of a particular placement. A copy, a split,
/// and a different recording on the same lane are distinct placements.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeMark {
    pub region: String,
    pub sources: String,
    pub first: u64,
    pub last_exclusive: u64,
}
impl TakeMark {
    fn valid(&self) -> bool {
        !self.region.is_empty()
            && self.region.len() <= 64
            && self.region.bytes().all(|v| v.is_ascii_digit())
            && valid_id(&self.sources)
            && self.first < self.last_exclusive
            && self.last_exclusive <= 1 << 48
    }

    /// Convert a nonempty half-open session interval to source samples.
    pub fn new(
        region: &str,
        sources: &[String],
        origin: u64,
        offset: u64,
        length: u64,
        range: [u64; 2],
    ) -> Option<Self> {
        if sources.is_empty()
            || sources
                .iter()
                .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()))
            || range[1] > origin.checked_add(length)?
        {
            return None;
        }
        let mark = Self {
            region: region.to_string(),
            sources: blake3::hash(&serde_json::to_vec(sources).ok()?).to_hex()[..32].to_owned(),
            first: offset.checked_add(range[0].checked_sub(origin)?)?,
            last_exclusive: offset.checked_add(range[1].checked_sub(origin)?)?,
        };
        mark.valid().then_some(mark)
    }
    pub fn locate(
        &self,
        region: &str,
        sources: &[String],
        origin: u64,
        offset: u64,
        length: u64,
    ) -> Option<[u64; 2]> {
        let range = [
            origin.checked_add(self.first.checked_sub(offset)?)?,
            origin.checked_add(self.last_exclusive.checked_sub(offset)?)?,
        ];
        (Self::new(region, sources, origin, offset, length, range)? == *self).then_some(range)
    }
}

impl Note {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_id(&self.id) || self.rate == 0 {
            return Err("Проверьте идентификатор и частоту заметки");
        }
        if self.text.trim().is_empty()
            || self.text.chars().count() > 768
            || self.text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err("Введите замечание длиной от 1 до 768 символов");
        }
        if let Target::Take { mark } = &self.target
            && !mark.valid()
        {
            return Err("Проверьте ссылку на дубль");
        }
        if let Target::Cue { mark } = &self.target
            && !mark.valid()
        {
            return Err("Проверьте ссылку на реплику");
        }
        if let Target::Audio { start, end, track } = &self.target
            && (end <= start
                || *end > 1 << 48
                || track.as_ref().is_some_and(|id| {
                    id.len() > 64 || id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit())
                }))
        {
            return Err("Проверьте дорожку и границы замечания");
        }
        if let Target::Frame { mark } = &self.target
            && !mark.valid()
        {
            return Err("Проверьте источник и область кадра");
        }
        self.encode().map(|_| ())
    }
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        let bytes = serde_json::to_vec(self).map_err(|_| "Не удалось сохранить замечание")?;
        if bytes.len() > MAX_BYTES {
            return Err("Сократите замечание");
        }
        Ok(bytes)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Book(Vec<Note>);
impl Book {
    pub fn load(records: impl IntoIterator<Item = Note>) -> Result<Self, &'static str> {
        let mut ids = BTreeSet::new();
        let mut notes = Vec::new();
        for n in records {
            n.validate()?;
            if !ids.insert(n.id.clone()) || notes.len() >= MAX_NOTES {
                return Err("Повторяющийся номер или слишком много замечаний");
            }
            notes.push(n)
        }
        Ok(Self(notes))
    }
    pub fn notes(&self) -> &[Note] {
        &self.0
    }

    pub fn add(
        &self,
        instance: &str,
        revision: u64,
        rate: u32,
        text: &str,
        target: Target,
    ) -> Result<Note, &'static str> {
        if self.0.len() >= MAX_NOTES {
            return Err("В этом снимке уже 512 замечаний");
        }
        let mut next = Note {
            id: String::new(),
            text: text.trim().to_owned(),
            target,
            revision,
            resolved: false,
            rate,
        };
        let mut hash = blake3::Hasher::new();
        hash.update(instance.as_bytes()).update(&next.encode()?);
        next.id = hash.finalize().to_hex()[..32].to_owned();
        next.validate()?;
        if self.0.iter().any(|n| n.id == next.id) {
            return Err("Замечание уже добавлено");
        }
        Ok(next)
    }
    pub fn resolve(&self, id: &str, resolved: bool) -> Result<Note, &'static str> {
        let mut next = self
            .0
            .iter()
            .find(|n| n.id == id)
            .ok_or("Замечание не найдено")?
            .clone();
        if next.resolved == resolved {
            return Err("Статус уже установлен");
        }
        next.resolved = resolved;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::{Book, Note, Target};
    fn audio(a: u64, b: u64) -> Target {
        Target::Audio {
            start: a,
            end: b,
            track: Some("214".into()),
        }
    }
    #[test]
    fn take_follows_original_samples_only_while_they_exist() {
        let ids = ["33".to_string(), "45".to_string()];
        let rev = [ids[1].clone(), ids[0].clone()];
        let mark = super::TakeMark::new("10", &ids, 90, 130, 100, [110, 111]).unwrap();
        assert_eq!((mark.first, mark.last_exclusive), (150, 151));
        assert_eq!(mark.locate("10", &ids, 120, 130, 100), Some([140, 141]));
        assert_eq!(mark.locate("10", &ids, 140, 150, 1), Some([140, 141]));
        assert!(mark.locate("10", &ids, 140, 151, 1).is_none());
        assert!(mark.locate("10", &ids, 140, 149, 1).is_none());
        assert!(mark.locate("11", &ids, 140, 150, 1).is_none());
        assert!(mark.locate("10", &rev, 140, 150, 1).is_none());
        assert!(mark.locate("10", &ids, u64::MAX, 0, 1).is_none());
        for range in [[89, 100], [95, 191], [101, 101], [130, 119]] {
            assert!(super::TakeMark::new("10", &ids, 90, 130, 100, range).is_none());
        }
    }
    #[test]
    fn exact_audio_bounds_and_independent_text_status() {
        let b = Book::default();
        let one = b
            .add("i", 8, 48000, "  проверить стык  ", audio(51, 52))
            .unwrap();
        let two = b.add("i", 9, 48000, "текст", Target::Text {}).unwrap();
        let read: Note = serde_json::from_slice(&one.encode().unwrap()).unwrap();
        assert_eq!(one, read);
        let b = Book::load([read, two.clone()]).unwrap();
        let done = b.resolve(&one.id, true).unwrap();
        assert_eq!(done.target, audio(51, 52));
        assert_eq!(done.text, "проверить стык");
        assert_eq!(done.id, one.id);
        assert!(done.resolved);
        assert!(!b.notes()[0].resolved);
        assert_eq!(&b.notes()[1], &two);
        assert_eq!(
            Book::load([done]).unwrap().resolve(&one.id, false).unwrap(),
            one
        );
    }
    #[test]
    fn invalid_or_duplicate_entries_do_not_become_a_partial_book() {
        let b = Book::default();
        for bad in [
            audio(7, 7),
            audio(9, 8),
            audio(0, 1 + (1 << 48)),
            Target::Audio {
                track: Some("../".into()),
                start: 0,
                end: 1,
            },
        ] {
            assert!(b.add("i", 0, 48000, "линия", bad).is_err());
        }
        for bad in ["\t", " \n ", "раз\0два", &"х".repeat(769)] {
            assert!(b.add("i", 0, 48000, bad, Target::Text {}).is_err());
        }
        let one = b.add("i", 1, 44100, "остаток", Target::Text {}).unwrap();
        assert!(Book::load([one.clone(), one.clone()]).is_err());
        assert!(Book::load([one.clone(), Note { rate: 0, ..one }]).is_err());
        assert!(serde_json::from_str::<Target>(r#"{"kind":"text","start":0}"#).is_err());
    }
}
