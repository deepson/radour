// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{ActorId, Error, Frame, Project, next_clock};
use crate::{Arrival, MicBlock, MonitorError, Playout, monitor::Monitor};
use alloc::collections::BTreeMap;
use core::num::NonZeroU64;

/// No record, arm or punch commands exist on the remote path.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Playback {
    pub frame: Frame,
    pub playing: bool,
}

/// Opaque handle for a live preview only. Rotate it when a source changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MonitorStream(pub u128);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MicInput {
    pub peer: ActorId,
    pub stream: MonitorStream,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Snapshot {
    pub project: Project,
    pub peer: ActorId,
    pub sequence: NonZeroU64,
    pub cursor: Frame,
    pub playback: Playback,
    pub offered_mic: Option<MonitorStream>,
}

/// Ephemeral local policy and the latest full snapshot for each peer.
/// The host decides whether to realize playback hints on its own transport.
pub struct Presence {
    project: Project,
    me: ActorId,
    sequence: u64,
    // Keep a watermark after disconnect so old packets cannot revive a peer.
    peers: BTreeMap<ActorId, (NonZeroU64, Option<Snapshot>)>,
    following: Option<ActorId>,
    recording: bool,
    mic: Option<MicInput>,
    monitor: Option<Monitor>,
}

impl Presence {
    pub fn new(project: Project, me: ActorId) -> Self {
        Self {
            project,
            me,
            sequence: 0,
            peers: BTreeMap::new(),
            following: None,
            recording: false,
            mic: None,
            monitor: None,
        }
    }

    pub fn publish(
        &mut self,
        cursor: Frame,
        playback: Playback,
        offered_mic: Option<MonitorStream>,
    ) -> Result<Snapshot, Error> {
        let sequence = next_clock(self.sequence)?;
        self.sequence = sequence.get();
        Ok(Snapshot {
            project: self.project,
            peer: self.me,
            sequence,
            cursor,
            playback,
            offered_mic,
        })
    }

    pub fn peer(&self, id: ActorId) -> Option<&Snapshot> {
        self.peers.get(&id)?.1.as_ref()
    }

    pub fn receive(&mut self, state: Snapshot) -> Result<Option<Playback>, Error> {
        if state.project != self.project {
            return Err(Error::WrongProject);
        }
        if state.peer == self.me
            || self
                .peers
                .get(&state.peer)
                .is_some_and(|(sequence, _)| *sequence >= state.sequence)
        {
            return Ok(None);
        }
        if self
            .mic
            .is_some_and(|m| m.peer == state.peer && Some(m.stream) != state.offered_mic)
        {
            self.set_mic(None);
        }
        let changed = self
            .peer(state.peer)
            .is_none_or(|old| old.playback != state.playback);
        self.peers.insert(state.peer, (state.sequence, Some(state)));
        Ok((changed && self.following == Some(state.peer)).then_some(state.playback))
    }

    /// Local action only. None unsubscribes immediately.
    pub fn follow(&mut self, peer: Option<ActorId>) -> Result<Option<Playback>, Error> {
        if peer.is_some() && self.recording {
            return Err(Error::Recording);
        }
        let hint = peer
            .map(|id| self.peer(id).map(|p| p.playback).ok_or(Error::UnknownPeer))
            .transpose()?;
        self.following = peer;
        Ok(hint)
    }

    /// Local record takes priority. Stopping does not re-enable follow.
    pub fn set_recording(&mut self, active: bool) {
        self.recording = active;
        if active {
            self.following = None;
        }
    }

    /// Explicit local choice of an offered preview, independent of follow.
    pub fn select_mic(&mut self, peer: Option<ActorId>) -> Result<(), Error> {
        let input = match peer {
            None => None,
            Some(id) => {
                let state = self.peer(id).ok_or(Error::UnknownPeer)?;
                Some(MicInput {
                    peer: id,
                    stream: state.offered_mic.ok_or(Error::NoMicOffer)?,
                })
            }
        };
        self.set_mic(input);
        Ok(())
    }

    pub fn mic(&self) -> Option<MicInput> {
        self.mic
    }

    /// Allocate the selected preview off the audio path. Use a fresh first
    /// block number at each subscription. Delay is in local read periods.
    /// Supports 1..=2048 mono frames per block and 0..=31 periods of delay.
    pub fn start_monitor(
        &mut self,
        first: u64,
        frames: usize,
        delay: usize,
    ) -> Result<(), MonitorError> {
        self.mic.ok_or(MonitorError::Inactive)?;
        self.monitor = Some(Monitor::new(first, frames, delay)?);
        Ok(())
    }

    pub fn push_mic(&mut self, block: MicBlock<'_>) -> Result<Arrival, MonitorError> {
        if block.project != self.project {
            return Err(MonitorError::WrongProject);
        }
        let monitor = self.monitor.as_mut().ok_or(MonitorError::Inactive)?;
        if self.mic != Some(block.input) {
            return Err(MonitorError::WrongInput);
        }
        monitor.push(block.number, block.samples)
    }

    /// One local simulation tick. Always overwrite the entire output, including
    /// on revocation, gaps and invalid buffer sizes. No allocation or waiting.
    pub fn read_mic(&mut self, out: &mut [f32]) -> Result<Playout, MonitorError> {
        out.fill(0.0);
        self.monitor
            .as_mut()
            .ok_or(MonitorError::Inactive)?
            .read(out)
    }

    fn set_mic(&mut self, input: Option<MicInput>) {
        if input != self.mic {
            self.monitor = None;
            self.mic = input;
        }
    }

    pub fn disconnect(&mut self, id: ActorId) {
        if let Some((_, snapshot)) = self.peers.get_mut(&id) {
            *snapshot = None;
        }
        if self.following == Some(id) {
            self.following = None;
        }
        if self.mic.is_some_and(|mic| mic.peer == id) {
            self.set_mic(None);
        }
    }
}
