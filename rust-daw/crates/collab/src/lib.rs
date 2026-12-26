// SPDX-License-Identifier: GPL-3.0-or-later
//! In-memory collaboration contract. No transport, I/O, wall clock, or audio
//! callbacks. Only edits belong in the durable project log.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod monitor;
mod original;
mod presence;
pub use monitor::{Arrival, MicBlock, MonitorError, Playout};
pub use original::{PcmError, VerifiedPcm};
pub use presence::{MicInput, MonitorStream, Playback, Presence, Snapshot};

use alloc::{collections::BTreeMap, string::String};
use core::num::{NonZeroU16, NonZeroU32, NonZeroU64};

pub type Frame = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProjectId(pub u128);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Project {
    pub id: ProjectId,
    pub sample_rate: NonZeroU32,
}

/// Unique writer identity. Concurrent devices must use distinct identities.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct ActorId(pub u128);

/// The field order is part of the merge policy. Actor breaks logical ties.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Stamp {
    pub clock: NonZeroU64,
    pub author: ActorId,
}

/// Derived from the creation edit, independent of track order and time.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct ObjectId(pub Stamp);

/// Reference to an immutable original. Never a real-time monitor stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OriginalPcm {
    pub blake3: [u8; 32],
    pub frames: NonZeroU64,
    pub sample_rate: NonZeroU32,
    pub channels: NonZeroU16,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Field {
    Label,
    Placement,
    Source,
    Gain,
    Removed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Change {
    Label(String),
    /// Movement is atomic. Never mix the track of one move with another's time.
    Placement {
        track: ObjectId,
        start: Frame,
    },
    Source(OriginalPcm),
    GainDb(i16),
    /// A tombstone survives late arrivals. Only Removed(false) restores it.
    Removed(bool),
}

impl Change {
    fn field(&self) -> Result<Field, Error> {
        match self {
            Self::Label(s)
                if s.trim().is_empty()
                    || s.chars().count() > 64
                    || s.contains(char::is_control) =>
            {
                Err(Error::BadLabel)
            }
            Self::GainDb(db) if !(-24..=12).contains(db) => Err(Error::BadGain),
            Self::Label(_) => Ok(Field::Label),
            Self::Placement { .. } => Ok(Field::Placement),
            Self::Source(_) => Ok(Field::Source),
            Self::GainDb(_) => Ok(Field::Gain),
            Self::Removed(_) => Ok(Field::Removed),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Edit {
    pub project: Project,
    pub stamp: Stamp,
    pub target: ObjectId,
    pub change: Change,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Applied {
    Current,
    Superseded,
    Duplicate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    WrongProject,
    ReusedStamp,
    SameWriter,
    StaleField,
    ClockExhausted,
    BadLabel,
    BadGain,
    UnknownPeer,
    NoMicOffer,
    Recording,
}

pub(crate) fn next_clock(clock: u64) -> Result<NonZeroU64, Error> {
    clock
        .checked_add(1)
        .and_then(NonZeroU64::new)
        .ok_or(Error::ClockExhausted)
}

/// Counts of newly learned edits, including superseded values.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Exchange {
    pub received: usize,
    pub sent: usize,
}

/// A log plus an index of the greatest stamp per (object, field).
/// Replay the complete log before resuming an existing author identity.
pub struct Replica {
    project: Project,
    me: ActorId,
    clock: u64,
    log: BTreeMap<Stamp, Edit>,
    current: BTreeMap<(ObjectId, Field), Stamp>,
}

impl Replica {
    pub fn new(project: Project, me: ActorId) -> Self {
        Self {
            project,
            me,
            clock: 0,
            log: BTreeMap::new(),
            current: BTreeMap::new(),
        }
    }

    pub fn create(&mut self, initial: Change) -> Result<Edit, Error> {
        self.issue(None, initial)
    }

    pub fn edit(&mut self, target: ObjectId, change: Change) -> Result<Edit, Error> {
        self.issue(Some(target), change)
    }

    /// Compensate a change only while its stamp still wins this field locally.
    /// This is a new edit, subject to normal conflict resolution after exchange.
    pub fn replace_if_current(
        &mut self,
        target: ObjectId,
        expected: Stamp,
        change: Change,
    ) -> Result<Edit, Error> {
        if self.current.get(&(target, change.field()?)) != Some(&expected) {
            return Err(Error::StaleField);
        }
        self.edit(target, change)
    }

    fn issue(&mut self, target: Option<ObjectId>, change: Change) -> Result<Edit, Error> {
        let stamp = Stamp {
            clock: next_clock(self.clock)?,
            author: self.me,
        };
        let edit = Edit {
            project: self.project,
            stamp,
            target: target.unwrap_or(ObjectId(stamp)),
            change,
        };
        self.apply(edit.clone())?;
        Ok(edit)
    }

    /// Accept out-of-order delivery, including an edit before creation.
    /// The caller authenticates the author and checks write permissions.
    pub fn apply(&mut self, edit: Edit) -> Result<Applied, Error> {
        if edit.project != self.project {
            return Err(Error::WrongProject);
        }
        if let Some(old) = self.log.get(&edit.stamp) {
            return if old == &edit {
                Ok(Applied::Duplicate)
            } else {
                Err(Error::ReusedStamp)
            };
        }
        let key = (edit.target, edit.change.field()?);
        self.clock = self.clock.max(edit.stamp.clock.get());
        let status = if self.current.get(&key).is_some_and(|s| *s > edit.stamp) {
            Applied::Superseded
        } else {
            self.current.insert(key, edit.stamp);
            Applied::Current
        };
        self.log.insert(edit.stamp, edit);
        Ok(status)
    }

    /// Rejoin two trusted, in-memory writers. Compare exact stamps, not just
    /// high watermarks: a newer packet does not acknowledge earlier packets.
    /// Check for divergent identities before changing either log.
    pub fn reconcile(&mut self, peer: &mut Self) -> Result<Exchange, Error> {
        if self.project != peer.project {
            return Err(Error::WrongProject);
        }
        if self.me == peer.me {
            return Err(Error::SameWriter);
        }
        for (stamp, edit) in &self.log {
            if peer.log.get(stamp).is_some_and(|other| other != edit) {
                return Err(Error::ReusedStamp);
            }
        }

        // Entries already passed apply() on the other replica. Importing
        // missing stamps cannot introduce a collision after the check above.
        let received = self.import_missing(peer)?;
        let sent = peer.import_missing(self)?;
        Ok(Exchange { received, sent })
    }

    fn import_missing(&mut self, peer: &Self) -> Result<usize, Error> {
        let before = self.log.len();
        for (stamp, edit) in &peer.log {
            if !self.log.contains_key(stamp) {
                self.apply(edit.clone())?;
            }
        }
        Ok(self.log.len() - before)
    }

    /// Raw field winner, also available on removed objects for inspection.
    pub fn get(&self, object: ObjectId, field: Field) -> Option<&Edit> {
        self.log.get(self.current.get(&(object, field))?)
    }

    /// Do not materialize objects before their creation arrives.
    pub fn visible(&self, object: ObjectId) -> bool {
        self.log
            .get(&object.0)
            .is_some_and(|creation| creation.target == object)
            && !matches!(
                self.get(object, Field::Removed).map(|op| &op.change),
                Some(Change::Removed(true))
            )
    }

    pub fn history(&self) -> impl Iterator<Item = &Edit> {
        self.log.values()
    }
}
