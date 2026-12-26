// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in project playback on the session owner, outside the audio and UI threads.
//! No device clock, PCM, cursor, capture or recording commands cross this boundary.
//! The caller maps any estimated event time onto its own monotonic timeline.
use crate::engine::{self, Engine, Snapshot, Transport, Version};
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Peer(pub u128);

/// A full playback state, not a delta. Frames are at the project sample rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub project: u128,
    pub rate: u32,
    pub peer: Peer,
    pub seq: NonZeroU64,
    pub frame: u64,
    pub playing: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Local,
    Follow(Peer),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Ignored,
    Superseded,
    Expired,
    Pending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Stop,
    Seek(i64),
    Play,
}

#[derive(Debug)]
pub enum Error {
    WrongProject,
    WrongSession,
    InvalidPosition,
    InvalidTime,
    SelfFollow,
    Following,
    Protected,
    Unconfirmed,
    SequenceExhausted,
    Engine(engine::Error),
}

impl From<engine::Error> for Error {
    fn from(error: engine::Error) -> Self {
        Self::Engine(error)
    }
}

/// Read and act synchronously under the same local ownership. Never enqueue
/// unguarded actions for later execution. Each successful action is confirmed.
pub trait LocalTransport {
    fn read(&mut self) -> Result<Snapshot, engine::Error>;
    fn perform(&mut self, version: &Version, action: Action) -> Result<Transport, engine::Error>;
}

impl LocalTransport for Engine {
    fn read(&mut self) -> Result<Snapshot, engine::Error> {
        self.snapshot()
    }

    fn perform(&mut self, version: &Version, action: Action) -> Result<Transport, engine::Error> {
        match action {
            Action::Stop => self.stop(),
            Action::Seek(sample) => self.seek(version, sample),
            Action::Play => self.play(version),
        }
    }
}

#[derive(Debug)]
pub enum Dispatch {
    Idle,
    Expired(NonZeroU64),
    Confirmed {
        seq: NonZeroU64,
        transport: Transport,
    },
}

struct Pending {
    event: Event,
    origin: Instant,
    received: Instant,
}

/// Create one controller per open session, only when collaboration is requested.
/// No automatic publishing, clock ticks or background work. Follow is local policy.
pub struct ProjectTransport {
    project: u128,
    me: Peer,
    instance: String,
    rate: u32,
    end: u64,
    max_age: Duration,
    last_sent: u64,
    seen: BTreeMap<Peer, u64>,
    follow: Option<(Peer, Instant)>,
    pending: Option<Pending>,
    protected: bool,
}

impl ProjectTransport {
    /// Restore the previous outgoing sequence for this identity, or use a new Peer.
    pub fn new(
        project: u128,
        me: Peer,
        opened: &Snapshot,
        last_sent: u64,
        max_age: Duration,
    ) -> Result<Self, Error> {
        let session = &opened.session;
        if session.rate == 0 || opened.version.instance.is_empty() {
            return Err(Error::WrongSession);
        }
        Ok(Self {
            project,
            me,
            instance: opened.version.instance.clone(),
            rate: session.rate,
            end: session.end.try_into().map_err(|_| Error::InvalidPosition)?,
            max_age,
            last_sent,
            seen: BTreeMap::new(),
            follow: None,
            pending: None,
            protected: session.transport.record_enabled || session.transport.recording,
        })
    }

    pub fn mode(&self) -> Mode {
        self.follow
            .map_or(Mode::Local, |(peer, _)| Mode::Follow(peer))
    }

    /// Use for local override, loss of the selected peer, or disconnect.
    /// Keep sequence watermarks so a reconnect cannot replay old commands.
    pub fn local(&mut self) {
        self.follow = None;
        self.pending = None;
    }

    /// Invoke on every local arm/record transition, even between two dispatches.
    /// Disarming never restores the subscription.
    pub fn observe(&mut self, transport: &Transport) {
        self.protected = transport.record_enabled || transport.recording;
        if self.protected {
            self.local();
        }
    }

    pub fn follow(&mut self, peer: Peer, now: Instant) -> Result<(), Error> {
        if self.protected {
            return Err(Error::Protected);
        }
        if peer == self.me {
            return Err(Error::SelfFollow);
        }
        self.pending = None;
        // Only local selection can allocate a watermark, never unsolicited events.
        self.seen.entry(peer).or_insert(0);
        self.follow = Some((peer, now));
        Ok(())
    }

    fn check(&mut self, state: &Snapshot) -> Result<(), Error> {
        let s = &state.session;
        if state.version.instance != self.instance
            || s.rate != self.rate
            || s.end != self.end as i64
        {
            return Err(Error::WrongSession);
        }
        let t = &s.transport;
        self.observe(t);
        if self.protected {
            return Err(Error::Protected);
        }
        if t.rolling == t.stopped {
            return Err(Error::Unconfirmed);
        }
        if !(0..=s.end).contains(&t.sample) {
            return Err(Error::InvalidPosition);
        }
        Ok(())
    }

    /// Explicit local publication only. Do not feed received states back to peers.
    pub fn publish(&mut self, state: &Snapshot) -> Result<Event, Error> {
        self.check(state)?;
        if self.follow.is_some() {
            return Err(Error::Following);
        }
        let seq = self
            .last_sent
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(Error::SequenceExhausted)?;
        self.last_sent = seq.get();
        let t = &state.session.transport;
        Ok(Event {
            project: self.project,
            rate: self.rate,
            peer: self.me,
            seq,
            frame: t.sample as u64,
            playing: t.rolling,
        })
    }

    /// origin and now are both local monotonic instants. Without an age estimate
    /// stamp at ingress, before any application queue. Never compare peer clocks.
    pub fn receive(
        &mut self,
        event: Event,
        origin: Instant,
        now: Instant,
    ) -> Result<Delivery, Error> {
        let Some(last) = self.seen.get_mut(&event.peer) else {
            return Ok(Delivery::Ignored);
        };
        if event.project != self.project || event.rate != self.rate {
            return Err(Error::WrongProject);
        }
        if event.frame > self.end {
            return Err(Error::InvalidPosition);
        }
        let age = now
            .checked_duration_since(origin)
            .ok_or(Error::InvalidTime)?;
        // Consume valid sequence numbers even while locally recording or
        // following another peer. A replay must not become a fresh Play.
        let previous = *last;
        *last = previous.max(event.seq.get());
        let Some((_, since)) = self.follow.filter(|(peer, _)| *peer == event.peer) else {
            return Ok(Delivery::Ignored);
        };
        if event.seq.get() <= previous {
            return Ok(Delivery::Superseded);
        }
        // A newer but expired Stop must still retire any earlier queued Play.
        self.pending = None;
        if origin < since || age > self.max_age {
            return Ok(Delivery::Expired);
        }
        self.pending = Some(Pending {
            event,
            origin,
            received: now,
        });
        Ok(Delivery::Pending)
    }

    /// Consume at most one latest state on the session owner. A failure cancels
    /// follow and is never retried. The clock is sampled after each blocking read.
    pub fn dispatch(
        &mut self,
        host: &mut impl LocalTransport,
        now: impl FnMut() -> Instant,
    ) -> Result<Dispatch, Error> {
        let Some(pending) = self.pending.take() else {
            return Ok(Dispatch::Idle);
        };
        let result = self.apply(host, pending, now);
        if result.is_err() {
            self.local();
        }
        result
    }

    fn apply(
        &mut self,
        host: &mut impl LocalTransport,
        Pending {
            event,
            origin,
            received,
        }: Pending,
        mut now: impl FnMut() -> Instant,
    ) -> Result<Dispatch, Error> {
        let seq = event.seq;
        // Never repeat a step. Re-read protection and activation before every
        // mutation, including Stop. A seek may require a preceding Stop.
        let mut checked_at = received;
        let mut stopped = false;
        let mut located = None;
        loop {
            let state = host.read()?;
            self.check(&state)?;
            let at = now();
            if at < checked_at {
                return Err(Error::InvalidTime);
            }
            checked_at = at;
            let age = at.duration_since(origin);
            if age > self.max_age {
                return Ok(Dispatch::Expired(seq));
            }
            let t = state.session.transport;
            // Only project transport advances. Freeze the target once located
            // so that elapsed seek time cannot cause an endless series of seeks.
            let elapsed = if event.playing {
                age.as_nanos() * u128::from(self.rate) / 1_000_000_000
            } else {
                0
            };
            let projected = (u128::from(event.frame) + elapsed).min(u128::from(self.end)) as i64;
            if located.is_some() && projected == self.end as i64 {
                // A slow locate outlived the remaining playback. Stay stopped.
                return Ok(Dispatch::Expired(seq));
            }
            let frame = located.unwrap_or(projected);
            let play = event.playing && frame < self.end as i64;
            // Don't interrupt rolling audio for jitter within one local block.
            let aligned = if play && t.rolling {
                t.sample.abs_diff(frame) <= u64::from(state.session.block_size)
            } else {
                t.sample == frame
            };
            if t.rolling == play && aligned {
                return Ok(Dispatch::Confirmed { seq, transport: t });
            }
            let action = if t.rolling && !stopped && located.is_none() {
                Action::Stop
            } else if t.stopped && !aligned && located.is_none() {
                Action::Seek(frame)
            } else if t.stopped && play && aligned {
                Action::Play
            } else {
                return Err(Error::Unconfirmed);
            };
            let transport = host.perform(&state.version, action)?;
            self.observe(&transport);
            if self.protected {
                return Err(Error::Protected);
            }
            match action {
                Action::Stop if transport.stopped && !transport.rolling => stopped = true,
                Action::Seek(_)
                    if transport.stopped && !transport.rolling && transport.sample == frame =>
                {
                    located = Some(frame);
                    if !play {
                        return Ok(Dispatch::Confirmed { seq, transport });
                    }
                }
                Action::Play if transport.rolling && !transport.stopped => {
                    return Ok(Dispatch::Confirmed { seq, transport });
                }
                _ => return Err(Error::Unconfirmed),
            }
        }
    }
}
