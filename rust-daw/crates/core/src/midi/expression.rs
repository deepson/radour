//! Offline dynamics and pedal edits. Keep the key's physical Note Off separate
//! from the later point at which the pedal lets the note go.
use super::{Error, NoteId, PianoRoll, RollNote, State};
use crate::midi::smf::Message;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// A controller is local to one SMF track and MIDI channel (both zero-based).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Lane {
    pub track: usize,
    pub channel: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Velocity {
    Set(u8),
    /// Saturates at 1..127 for attacks, 0..127 for releases.
    Offset(i16),
    /// Interpolate between earliest and latest selected attacks, rounded
    /// to the nearest integer. Simultaneous attacks share one value.
    Ramp {
        from: u8,
        to: u8,
    },
}

impl Velocity {
    fn validate(self, min: u8) -> Result<(), Error> {
        let valid = |v| (min..=127).contains(&v);
        match self {
            Self::Set(v) if !valid(v) => Err(Error::Invalid("velocity")),
            Self::Ramp { from, to } if !valid(from) || !valid(to) => {
                Err(Error::Invalid("velocity ramp"))
            }
            _ => Ok(()),
        }
    }

    fn at(self, old: u8, min: u8, pos: u64, span: u64) -> u8 {
        match self {
            Self::Offset(delta) => {
                (i32::from(old) + i32::from(delta)).clamp(i32::from(min), 127) as u8
            }
            Self::Set(v) => v,
            Self::Ramp { from, .. } if span == 0 => from,
            Self::Ramp { from, to } => {
                let (x, d) = (u128::from(pos), u128::from(span));
                ((u128::from(from) * (d - x) + u128::from(to) * x + d / 2) / d) as u8
            }
        }
    }
}

pub(super) fn velocities(
    notes: &mut BTreeMap<NoteId, RollNote>,
    ids: &[NoteId],
    attack: Option<Velocity>,
    release: Option<Velocity>,
) -> Result<(), Error> {
    if attack.is_none() && release.is_none() {
        return Err(Error::Invalid("no velocity target"));
    }
    if let Some(v) = attack {
        v.validate(1)?;
    }
    if let Some(v) = release {
        v.validate(0)?;
    }
    let ids = ids.iter().collect::<BTreeSet<_>>();
    let mut first = u64::MAX;
    let mut last = 0;
    for id in &ids {
        let tick = notes.get(id).ok_or(Error::MissingNote)?.start;
        first = first.min(tick);
        last = last.max(tick);
    }
    for id in ids {
        let n = notes.get_mut(id).ok_or(Error::MissingNote)?;
        if let Some(v) = attack {
            n.velocity = v.at(n.velocity, 1, n.start - first, last - first);
        }
        if let Some(v) = release {
            n.release = v.at(n.release, 0, n.start - first, last - first);
        }
    }
    Ok(())
}

pub(super) type Key = (Lane, u64, u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Control {
    Pedal(u8),
    Reset(u8),
}
impl Control {
    pub fn message(self, channel: u8) -> Message<'static> {
        match self {
            Self::Pedal(v) => Message::Channel(0xb0 | channel, 64, v),
            Self::Reset(v) => Message::Channel(0xb0 | channel, 121, v),
        }
    }
    fn value(self) -> u8 {
        match self {
            Self::Pedal(v) => v,
            Self::Reset(_) => 0,
        }
    }
}

impl State {
    fn before(&self, key: Key) -> u8 {
        self.controls
            .range((key.0, 0, 0)..key)
            .next_back()
            .map_or(0, |(_, v)| v.value())
    }
}

impl PianoRoll<'_> {
    fn validate_lane(&self, lane: Lane) -> Result<(), Error> {
        if lane.track >= self.track_count() || lane.channel > 15 {
            return Err(Error::Invalid("track or channel"));
        }
        Ok(())
    }

    /// Raw CC64 points in file order within each tick, including duplicates.
    pub fn pedal_events(&self, lane: Lane) -> Result<impl Iterator<Item = (u64, u8)> + '_, Error> {
        self.validate_lane(lane)?;
        Ok(self
            .state
            .controls
            .range((lane, 0, 0)..=(lane, u64::MAX, u64::MAX))
            .filter_map(|(&(_, tick, _), &v)| match v {
                Control::Pedal(value) => Some((tick, value)),
                Control::Reset(_) => None,
            }))
    }

    /// CC64 after all messages at tick, including Reset All Controllers.
    pub fn pedal_at(&self, lane: Lane, tick: u64) -> Result<u8, Error> {
        self.validate_lane(lane)?;
        Ok(self.state.before((lane, tick, u64::MAX)))
    }

    /// End of a key's sustain, using the CC64 switch threshold and exact
    /// event order at Note Off. An unlifted pedal is capped at track end.
    /// This does not model envelopes, voice stealing or other pedals.
    pub fn sustained_end(&self, id: NoteId) -> Result<u64, Error> {
        let note = self.notes().get(&id).ok_or(Error::MissingNote)?;
        let lane = Lane {
            track: note.track,
            channel: note.channel,
        };
        let end = note.start + note.length;
        let key = (lane, end, id.1);
        if self.state.before(key) < 64 {
            return Ok(end);
        }
        for (&(_, tick, _), &value) in self.state.controls.range(key..=(lane, u64::MAX, u64::MAX)) {
            if value.value() < 64 {
                return Ok(tick);
            }
        }
        // A later edit may have extended the original EOT.
        let track = note.track;
        let ends = self
            .notes()
            .values()
            .filter(|n| n.track == track)
            .map(|n| n.start + n.length);
        let tempos = self
            .state
            .tempos
            .keys()
            .filter(|(_, t, _)| *t == track)
            .map(|(tick, _, _)| *tick);
        let controls = self
            .state
            .controls
            .keys()
            .filter(|(l, _, _)| l.track == track)
            .map(|(_, tick, _)| *tick);
        Ok(ends
            .chain(tempos)
            .chain(controls)
            .fold(self.file.tracks[track].end, u64::max))
    }

    // If an existing CC64/121 sets the boundary value itself, avoid an
    // artificial pedal-up/down pair. A preceding same-tick key release must
    // still see the original entering value, even on overlapping notes.
    fn needs_boundary(&self, state: &State, lane: Lane, tick: u64) -> bool {
        let Some((&(_, _, order), _)) = state
            .controls
            .range((lane, tick, 0)..=(lane, tick, u64::MAX))
            .next()
        else {
            return true;
        };
        state.notes.iter().any(|(id, n)| {
            n.track == lane.track
                && n.channel == lane.channel
                && ((n.start + n.length == tick && id.1 < order)
                    || (n.start == tick && id.0 < order))
        }) || self.fixed[lane.track].iter().any(|e| {
            e.tick == tick
                && e.order < order
                && matches!(e.msg, Message::Channel(status,..) if status&15==lane.channel)
        })
    }

    pub(super) fn sustain(
        &self,
        state: &mut State,
        lane: Lane,
        ticks: &Range<u64>,
        value: u8,
    ) -> Result<(), Error> {
        self.validate_lane(lane)?;
        if ticks.is_empty() || value > 127 {
            return Err(Error::Invalid("pedal interval or value"));
        }
        let start = (lane, ticks.start, 0);
        let end = (lane, ticks.end, 0);
        let entering = state.before(start);
        let leaving = state.before(end);
        let restore = leaving != value && self.needs_boundary(state, lane, ticks.end);
        let inside: Vec<_> = state
            .controls
            .range(start..end)
            .map(|(&key, &c)| (key, c))
            .collect();

        // Reuse a leading pedal event (including its original order and
        // Evoral tag) when there is no intervening channel event.
        let leading = inside.first().filter(|((_, tick, _), _)| {
            *tick == ticks.start && !self.needs_boundary(state, lane, *tick)
        });
        let initial = match leading {
            Some(&(key, Control::Pedal(_))) => Some(key),
            Some((_, Control::Reset(_))) => None,
            None if entering != value => Some((lane, ticks.start, u64::from(lane.channel))),
            None => None,
        };
        // Orders 0..15 are reserved for boundary values before the first
        // source message. The spare position after a reset reasserts the
        // requested pedal value without changing or deleting CC121.
        let boundary = u64::from(lane.channel);
        for (key, control) in &inside {
            if matches!(control, Control::Pedal(_)) {
                state.controls.remove(key);
            }
        }
        for ((_, tick, order), control) in inside {
            if matches!(control, Control::Reset(_)) && value != 0 {
                state
                    .controls
                    .insert((lane, tick, order + 1), Control::Pedal(value));
            }
        }
        if let Some(key) = initial {
            state.controls.insert(key, Control::Pedal(value));
        }
        if restore {
            state
                .controls
                .insert((lane, ticks.end, boundary), Control::Pedal(leaving));
        }
        Ok(())
    }
}
