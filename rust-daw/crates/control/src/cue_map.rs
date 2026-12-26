// SPDX-License-Identifier: GPL-3.0-or-later
//! Two writers on an immutable cue sheet. All journal work is off the audio
//! thread. A preview borrows only the chosen span of the local mono source.
#![cfg(unix)]
#![forbid(unsafe_code)]

use crate::project_transport::Peer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;

mod exchange;
pub use exchange::Exchange;

const VERSION: u8 = 1;
const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub id: u64,
    pub text: String,
    pub actor: String,
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub project: u128,
    pub id: u128,
    pub rate: u32,
    pub end: u64,
    pub cues: Vec<Cue>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Field {
    Text,
    Actor,
    Range,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    Text(String),
    Actor(String),
    /// Atomic half-open interval in project samples.
    Range {
        start: u64,
        end: u64,
    },
}

impl Change {
    fn validate(&self, end_frame: u64) -> Result<Field, Error> {
        match self {
            Self::Text(s) if s.len() <= 256 * 1024 && !s.trim().is_empty() && !s.contains('\0') => {
                Ok(Field::Text)
            }
            Self::Actor(s) if s.len() <= 4096 && !s.chars().any(char::is_control) => {
                Ok(Field::Actor)
            }
            Self::Range { start, end } if start < end && *end <= end_frame => Ok(Field::Range),
            _ => Err(Error::InvalidValue),
        }
    }
}

/// Lexicographic order gives every replica the same provisional winner.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub clock: u64,
    pub author: u128,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Operation {
    Set(Change),
    Undo(Stamp),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub stamp: Stamp,
    pub cue: u64,
    pub operation: Operation,
    // Last observed Lamport clock for each writer in increasing Peer order.
    seen: [u64; 2],
}

#[derive(Debug)]
pub enum Error {
    InvalidValue,
    UnknownCue,
    WrongDocument,
    WrongWriter,
    Stale,
    Collision,
    BrokenHistory,
    Exhausted,
    TooLarge,
    Protocol,
    Closed,
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive<Base = Document, Entries = Vec<Edit>> {
    version: u8,
    base: Base,
    writers: [u128; 2],
    edits: Entries,
}

/// One local writer for this document. Keep the same writer identity when restoring.
pub struct CueMap {
    base: Document,
    writers: [u128; 2],
    me: Peer,
    seen: [u64; 2],
    edits: BTreeMap<Stamp, Edit>,
    history: BTreeMap<(u64, Field), [Vec<Stamp>; 2]>,
    retracted: BTreeMap<Stamp, Stamp>,
    archive_size: usize,
    cursor: u64,
}

impl CueMap {
    pub fn new(mut base: Document, me: Peer, other: Peer) -> Result<Self, Error> {
        if me == other {
            return Err(Error::WrongWriter);
        }
        if base.rate == 0
            || base.end == 0
            || base.end > i64::MAX as u64
            || base.cues.len() > 100_000
        {
            return Err(Error::InvalidValue);
        }
        base.cues.sort_by_key(|cue| cue.id);
        let mut last = None;
        let mut text_bytes = 0;
        for cue in &base.cues {
            text_bytes += cue.text.len() + cue.actor.len();
            if text_bytes > MAX_BYTES {
                return Err(Error::TooLarge);
            }
            if last == Some(cue.id) {
                return Err(Error::Collision);
            }
            last = Some(cue.id);
            Change::Text(cue.text.clone()).validate(base.end)?;
            Change::Actor(cue.actor.clone()).validate(base.end)?;
            Change::Range {
                start: cue.start,
                end: cue.end,
            }
            .validate(base.end)?;
        }
        let mut writers = [me.0, other.0];
        writers.sort();
        let mut map = Self {
            base,
            writers,
            me,
            seen: [0; 2],
            edits: BTreeMap::new(),
            history: BTreeMap::new(),
            retracted: BTreeMap::new(),
            cursor: 0,
            archive_size: 0,
        };
        map.archive_size = map.save()?.len();
        Ok(map)
    }

    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    pub fn move_cursor(&mut self, frame: u64) -> Result<(), Error> {
        if frame > self.base.end {
            return Err(Error::InvalidValue);
        }
        self.cursor = frame;
        Ok(())
    }

    pub fn history(&self) -> impl ExactSizeIterator<Item = &Edit> {
        self.edits.values()
    }

    fn original(&self, id: u64) -> Result<&Cue, Error> {
        self.base
            .cues
            .binary_search_by_key(&id, |c| c.id)
            .map(|i| &self.base.cues[i])
            .map_err(|_| Error::UnknownCue)
    }

    /// The first entry wins for playback. Two entries denote a conflict.
    /// A later edit made after seeing both resolves it without losing history.
    pub fn variants(&self, cue: u64, field: Field) -> Vec<&Edit> {
        self.variants_at(cue, field, self.seen)
    }

    fn variants_at(&self, cue: u64, field: Field, seen: [u64; 2]) -> Vec<&Edit> {
        let Some(history) = self.history.get(&(cue, field)) else {
            return vec![];
        };
        let latest: [_; 2] = std::array::from_fn(|i| {
            history[i]
                .iter()
                .rev()
                .find(|stamp| {
                    stamp.clock <= seen[i]
                        && self
                            .retracted
                            .get(stamp)
                            .is_none_or(|undo| undo.clock > seen[i])
                })
                .map(|stamp| &self.edits[stamp])
        });
        let mut result = Vec::new();
        for (i, own) in latest.iter().enumerate() {
            if let Some(edit) = own
                && latest[1 - i].is_none_or(|other| other.seen[i] < edit.stamp.clock)
            {
                result.push(*edit);
            }
        }
        result.sort_by_key(|edit| std::cmp::Reverse(edit.stamp));
        result
    }

    pub fn cue(&self, id: u64) -> Result<Cue, Error> {
        let mut cue = self.original(id)?.clone();
        self.project(&mut cue);
        Ok(cue)
    }

    /// The current sheet for the editor, including provisional winners, in
    /// timeline order. Stable IDs survive reordering and archive replay.
    pub fn document(&self) -> Document {
        let mut current = self.base.clone();
        for cue in &mut current.cues {
            self.project(cue);
        }
        current.cues.sort_by_key(|cue| (cue.start, cue.id));
        current
    }

    fn project(&self, cue: &mut Cue) {
        for field in [Field::Actor, Field::Text, Field::Range] {
            if let Some(edit) = self.variants(cue.id, field).first()
                && let Operation::Set(change) = &edit.operation
            {
                match change {
                    Change::Text(s) => cue.text.clone_from(s),
                    Change::Actor(s) => cue.actor.clone_from(s),
                    Change::Range { start, end } => {
                        cue.start = *start;
                        cue.end = *end;
                    }
                }
            }
        }
    }

    pub fn edit(&mut self, cue: u64, change: Change) -> Result<Stamp, Error> {
        self.issue(cue, Operation::Set(change))
    }

    /// A compensation retracts only the current writer's winning assignment.
    /// An unseen concurrent remote value survives, even if delivered later.
    pub fn undo(&mut self, expected: Stamp) -> Result<Stamp, Error> {
        if expected.author != self.me.0 {
            return Err(Error::WrongWriter);
        }
        let edit = self.edits.get(&expected).ok_or(Error::Stale)?;
        let Operation::Set(change) = &edit.operation else {
            return Err(Error::Stale);
        };
        let field = change.validate(self.base.end)?;
        if self.variants(edit.cue, field).first().map(|e| e.stamp) != Some(expected) {
            return Err(Error::Stale);
        }
        self.issue(edit.cue, Operation::Undo(expected))
    }

    fn issue(&mut self, cue: u64, operation: Operation) -> Result<Stamp, Error> {
        let clock = self.seen[0]
            .max(self.seen[1])
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        let stamp = Stamp {
            clock,
            author: self.me.0,
        };
        self.apply(Edit {
            stamp,
            cue,
            operation,
            seen: self.seen,
        })?;
        Ok(stamp)
    }

    // Archives replay in total stamp order, so both causal predecessors must
    // already exist. Never infer ancestry from the receiving side's wall clock.
    fn apply(&mut self, edit: Edit) -> Result<(), Error> {
        let stamp = edit.stamp;
        if let Some(previous) = self.edits.get(&stamp) {
            return if *previous == edit {
                Ok(())
            } else {
                Err(Error::Collision)
            };
        }
        let writer = self
            .writers
            .iter()
            .position(|&id| id == stamp.author)
            .ok_or(Error::WrongWriter)?;
        self.original(edit.cue)?;
        if edit.seen[writer] != self.seen[writer]
            || edit.seen[0].max(edit.seen[1]).checked_add(1) != Some(stamp.clock)
        {
            return Err(Error::BrokenHistory);
        }
        for (i, &clock) in edit.seen.iter().enumerate() {
            if clock == 0 {
                continue;
            }
            let parent = self
                .edits
                .get(&Stamp {
                    clock,
                    author: self.writers[i],
                })
                .ok_or(Error::BrokenHistory)?;
            if parent.seen[1 - i] > edit.seen[1 - i] {
                return Err(Error::BrokenHistory);
            }
        }
        let field = match &edit.operation {
            Operation::Set(change) => change.validate(self.base.end)?,
            Operation::Undo(target) => {
                let previous = self.edits.get(target).ok_or(Error::BrokenHistory)?;
                let Operation::Set(change) = &previous.operation else {
                    return Err(Error::BrokenHistory);
                };
                // Validate against what the undo author saw, not against a
                // potentially newer winning value on this replica.
                let field = change.validate(self.base.end)?;
                if target.author != stamp.author
                    || previous.cue != edit.cue
                    || self
                        .variants_at(edit.cue, field, edit.seen)
                        .first()
                        .map(|e| e.stamp)
                        != Some(*target)
                {
                    return Err(Error::BrokenHistory);
                }
                field
            }
        };
        // Preserve the ability to save or exchange the full history after any
        // accepted change. Charge the separator between serialized entries.
        let size = self.archive_size + encode(&edit)?.len() + usize::from(!self.edits.is_empty());
        if size > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        match &edit.operation {
            Operation::Set(_) => {
                self.history.entry((edit.cue, field)).or_default()[writer].push(stamp)
            }
            Operation::Undo(target) => {
                self.retracted.insert(*target, stamp);
            }
        }
        self.archive_size = size;
        self.seen[writer] = stamp.clock;
        self.edits.insert(stamp, edit);
        Ok(())
    }

    /// Stable project history. Private cursors and playback never enter it.
    pub fn save(&self) -> Result<Vec<u8>, Error> {
        encode(&Archive {
            version: VERSION,
            base: &self.base,
            writers: self.writers,
            edits: self.history().collect::<Vec<_>>(),
        })
    }

    pub fn restore(bytes: &[u8], me: Peer) -> Result<Self, Error> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let archive: Archive = serde_json::from_slice(bytes).map_err(|_| Error::Protocol)?;
        if archive.version != VERSION {
            return Err(Error::Protocol);
        }
        let [a, b] = archive.writers;
        if a >= b || !archive.writers.contains(&me.0) {
            return Err(Error::WrongWriter);
        }
        let mut map = Self::new(archive.base, me, Peer(if me.0 == a { b } else { a }))?;
        for edit in archive.edits {
            map.apply(edit)?;
        }
        Ok(map)
    }

    /// Construct off the audio thread. Later edits cannot move this span.
    pub fn preview<'a>(&self, id: u64, rate: u32, pcm: &'a [f32]) -> Result<Preview<'a>, Error> {
        if rate != self.base.rate {
            return Err(Error::WrongDocument);
        }
        let cue = self.cue(id)?;
        let start = usize::try_from(cue.start).map_err(|_| Error::InvalidValue)?;
        let end = usize::try_from(cue.end).map_err(|_| Error::InvalidValue)?;
        Ok(Preview {
            rest: pcm.get(start..end).ok_or(Error::InvalidValue)?,
        })
    }
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Protocol)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    Ok(bytes)
}

pub struct Preview<'a> {
    rest: &'a [f32],
}

impl Preview<'_> {
    /// Returns actual local frames, padding the final output period with silence.
    pub fn render(&mut self, out: &mut [f32]) -> usize {
        let count = out.len().min(self.rest.len());
        let (pcm, rest) = self.rest.split_at(count);
        out[..count].copy_from_slice(pcm);
        out[count..].fill(0.0);
        self.rest = rest;
        count
    }
}
