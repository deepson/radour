// SPDX-License-Identifier: GPL-3.0-or-later
//! Two local session owners on two anonymous OS pipes. No listener or
//! service. IPC is synchronous, for control code only. Capture and render do
//! not touch the pipes. Original audio never comes from the monitor.
#![cfg(unix)]
#![forbid(unsafe_code)]

use crate::engine::{Snapshot, Transport};
use crate::project_transport::{
    self as transport, Delivery, Dispatch, Event, LocalTransport, Mode, Peer, ProjectTransport,
};
use crate::remote_input::{
    self as input, Arrival, Buffering, Capture, Captured, Original, Packet, Playout, RemoteInput,
    Report, Stream,
};
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

const BARRIER: u8 = 1;
const POSITION: u8 = 2;
const PCM: u8 = 3;
const REVOKE: u8 = 4;
const MAX_MESSAGE: usize = 1 + 8 + 4 * input::MAX_FRAMES;

/// Keep one endpoint. Transfer the other reader and writer to the peer
/// process as inherited descriptors, closing unused copies for reliable EOF.
pub struct Link {
    pub inbound: PipeReader,
    pub outbound: PipeWriter,
}

impl Link {
    pub fn pair() -> io::Result<(Self, Self)> {
        let (a_in, b_out) = io::pipe()?;
        let (b_in, a_out) = io::pipe()?;
        Ok((
            Self {
                inbound: a_in,
                outbound: a_out,
            },
            Self {
                inbound: b_in,
                outbound: b_out,
            },
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Pair {
    pub project: u128,
    pub epoch: u128,
    pub me: Peer,
    pub other: Peer,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Protocol,
    Closed,
    NotSubscribed,
    AlreadyCapturing,
    Transport(transport::Error),
    Audio(input::Error),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<transport::Error> for Error {
    fn from(e: transport::Error) -> Self {
        Self::Transport(e)
    }
}
impl From<input::Error> for Error {
    fn from(e: input::Error) -> Self {
        Self::Audio(e)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sharing {
    LocalOnly,
    Monitor,
}

#[derive(Debug)]
pub enum Update {
    /// Tag subsequent explicit publications. Does not change local playback.
    Barrier(u64),
    Position {
        event: Event,
        delivery: Delivery,
    },
    Audio {
        seq: u64,
        result: Result<Arrival, input::Error>,
    },
    Revoked,
}

fn write_frame(link: &mut Link, data: &[u8]) -> Result<(), Error> {
    if !(1..=MAX_MESSAGE).contains(&data.len()) {
        return Err(Error::Protocol);
    }
    link.outbound
        .write_all(&(data.len() as u16).to_le_bytes())?;
    link.outbound.write_all(data)?;
    Ok(())
}

fn read_frame(link: &mut Link) -> Result<Vec<u8>, Error> {
    let mut size = [0; 2];
    link.inbound.read_exact(&mut size)?;
    let len = u16::from_le_bytes(size) as usize;
    if !(1..=MAX_MESSAGE).contains(&len) {
        return Err(Error::Protocol);
    }
    let mut message = vec![0; len];
    link.inbound.read_exact(&mut message)?;
    Ok(message)
}

fn take<const N: usize>(data: &mut &[u8]) -> Result<[u8; N], Error> {
    let (value, rest) = data.split_first_chunk().ok_or(Error::Protocol)?;
    *data = rest;
    Ok(*value)
}

fn header(stream: Stream, end: i64) -> Vec<u8> {
    let mut data = b"DLCP\x01".to_vec();
    for field in [stream.project, stream.epoch, stream.source, stream.listener] {
        data.extend_from_slice(&field.to_le_bytes());
    }
    data.extend_from_slice(&stream.rate.get().to_le_bytes());
    data.extend_from_slice(&end.to_le_bytes());
    data
}

/// The participants agree on project geometry, each other's identity and a
/// fresh epoch. Each side independently opts into receiving one mono stream.
pub struct LocalCollab<'a> {
    link: Option<Link>,
    end: u64,
    outgoing: Stream,
    controller: ProjectTransport,
    generation: u64,
    peer_generation: u64,
    send_frames: usize,
    receive_frames: usize,
    monitor: Option<RemoteInput>,
    take: Option<Capture<'a>>,
}

impl<'a> LocalCollab<'a> {
    /// Both peers write a small hello before reading. Thereafter drain each
    /// direction regularly. A partial write or malformed frame is fatal.
    pub fn join(
        mut link: Link,
        pair: Pair,
        opened: &Snapshot,
        listen: Option<Buffering>,
        max_age: Duration,
        last_sent: u64,
    ) -> Result<Self, Error> {
        if pair.me == pair.other {
            return Err(Error::Protocol);
        }
        let controller = ProjectTransport::new(pair.project, pair.me, opened, last_sent, max_age)?;
        let outgoing = Stream {
            project: pair.project,
            source: pair.me.0,
            listener: pair.other.0,
            epoch: pair.epoch,
            rate: NonZeroU32::new(opened.session.rate).ok_or(Error::Protocol)?,
        };
        let incoming = Stream {
            source: pair.other.0,
            listener: pair.me.0,
            ..outgoing
        };
        let monitor = listen
            .map(|cfg| RemoteInput::subscribe(incoming, incoming.rate, 0, cfg))
            .transpose()?;
        let receive_frames = listen.map_or(0, |cfg| cfg.frames);
        let mut hello = header(outgoing, opened.session.end);
        hello.extend_from_slice(&(receive_frames as u16).to_le_bytes());
        write_frame(&mut link, &hello)?;
        let remote = read_frame(&mut link)?;
        let expected = header(incoming, opened.session.end);
        let mut body = remote.strip_prefix(&expected[..]).ok_or(Error::Protocol)?;
        let send_frames = u16::from_le_bytes(take(&mut body)?) as usize;
        if !body.is_empty() || send_frames > input::MAX_FRAMES {
            return Err(Error::Protocol);
        }
        Ok(Self {
            link: Some(link),
            end: opened.session.end as u64,
            outgoing,
            controller,
            generation: 0,
            peer_generation: 0,
            send_frames,
            receive_frames,
            monitor,
            take: None,
        })
    }

    fn connected(&self) -> Result<(), Error> {
        if self.link.is_none() {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }

    fn send(&mut self, data: &[u8]) -> Result<(), Error> {
        let link = self.link.as_mut().ok_or(Error::Closed)?;
        if let Err(e) = write_frame(link, data) {
            self.disconnect();
            return Err(e);
        }
        Ok(())
    }

    pub fn mode(&self) -> Mode {
        self.controller.mode()
    }

    pub fn local(&mut self) {
        self.controller.local();
    }

    pub fn observe(&mut self, transport: &Transport) {
        self.controller.observe(transport);
    }

    /// The peer must consume this barrier before any packet from it may move
    /// this playhead. Old bytes already in the pipe cannot acquire new consent.
    pub fn follow(&mut self) -> Result<(), Error> {
        self.connected()?;
        if self.take.is_some() {
            return Err(transport::Error::Protected.into());
        }
        let generation = self.generation.checked_add(1).ok_or(Error::Protocol)?;
        self.controller
            .follow(Peer(self.outgoing.listener), Instant::now())?;
        self.generation = generation;
        let mut msg = vec![BARRIER];
        msg.extend_from_slice(&generation.to_le_bytes());
        self.send(&msg)
    }

    pub fn publish(&mut self, snapshot: &Snapshot) -> Result<Event, Error> {
        self.connected()?;
        if self.take.is_some() {
            return Err(transport::Error::Protected.into());
        }
        let event = self.controller.publish(snapshot)?;
        let mut msg = vec![POSITION];
        msg.extend_from_slice(&self.peer_generation.to_le_bytes());
        msg.extend_from_slice(&event.seq.get().to_le_bytes());
        msg.extend_from_slice(&event.frame.to_le_bytes());
        msg.push(u8::from(event.playing));
        self.send(&msg)?;
        Ok(event)
    }

    /// Execute on this session owner only, after handling local record changes.
    pub fn dispatch(&mut self, host: &mut impl LocalTransport) -> Result<Dispatch, Error> {
        self.connected()?;
        Ok(self.controller.dispatch(host, Instant::now)?)
    }

    /// Only a local action can start capture. A missing or incompatible
    /// subscription must never dictate the recorder's period or block a take.
    /// The return value reports the actual choice. One shared take per epoch.
    pub fn start_take(
        &mut self,
        frames: usize,
        storage: &'a mut [f32],
        requested: Sharing,
    ) -> Result<Sharing, Error> {
        if self.take.is_some() {
            return Err(Error::AlreadyCapturing);
        }
        let mut take = Capture::start(self.outgoing, frames, 0, storage)?;
        let sharing = if requested == Sharing::Monitor && frames == self.send_frames {
            Sharing::Monitor
        } else {
            take.revoke();
            self.send_frames = 0;
            Sharing::LocalOnly
        };
        self.local();
        self.take = Some(take);
        Ok(sharing)
    }

    /// No IPC. Remains usable after revoke, disconnect or a failed write.
    pub fn capture<'b>(&mut self, input: &'b [f32]) -> Result<Captured<'b>, Error> {
        Ok(self
            .take
            .as_mut()
            .ok_or(Error::NotSubscribed)?
            .capture(input)?)
    }

    /// Send off the audio thread, before reusing the packet's input storage.
    pub fn send_audio(&mut self, packet: Packet<'_>) -> Result<(), Error> {
        self.connected()?;
        if self.take.is_none() || self.send_frames == 0 {
            return Err(Error::NotSubscribed);
        }
        if packet.stream != self.outgoing || packet.pcm.len() != self.send_frames {
            return Err(Error::Protocol);
        }
        let mut msg = Vec::with_capacity(9 + self.send_frames * 4);
        msg.push(PCM);
        msg.extend_from_slice(&packet.seq.to_le_bytes());
        for sample in packet.pcm {
            msg.extend_from_slice(&sample.to_le_bytes());
        }
        self.send(&msg)
    }

    /// Explicitly withdraw sharing, keeping the local take running.
    pub fn revoke(&mut self) -> Result<(), Error> {
        if self.send_frames == 0 {
            return Ok(());
        }
        if let Some(take) = &mut self.take {
            take.revoke();
        }
        self.send_frames = 0;
        self.send(&[REVOKE])
    }

    /// No I/O. For immediate withdrawal call revoke before finishing.
    pub fn finish_take(&mut self) -> Option<Original<'a>> {
        let take = self.take.take()?;
        self.send_frames = 0;
        Some(take.finish())
    }

    /// Audio callback. No IPC, heap operations or partial output.
    pub fn render(&mut self, out: &mut [f32]) -> Result<Playout, Error> {
        match &mut self.monitor {
            Some(monitor) => Ok(monitor.render(out)?),
            None => {
                out.fill(0.0);
                Err(Error::NotSubscribed)
            }
        }
    }

    pub fn report(&self) -> Option<Report> {
        self.monitor.as_ref().map(RemoteInput::report)
    }

    pub fn mute(&mut self) {
        if let Some(monitor) = &mut self.monitor {
            monitor.revoke();
        }
    }

    /// Blocking control-side read of a single bounded frame. No remote command
    /// can start recording, select a leader, open a file or change the project.
    pub fn receive(&mut self) -> Result<Update, Error> {
        let link = self.link.as_mut().ok_or(Error::Closed)?;
        let result = read_frame(link).and_then(|frame| self.decode(&frame));
        if result.is_err() {
            self.disconnect();
        }
        result
    }

    fn decode(&mut self, mut data: &[u8]) -> Result<Update, Error> {
        match take::<1>(&mut data)?[0] {
            BARRIER if data.len() == 8 => {
                let generation = u64::from_le_bytes(take(&mut data)?);
                if generation <= self.peer_generation {
                    return Err(Error::Protocol);
                }
                self.peer_generation = generation;
                Ok(Update::Barrier(generation))
            }
            POSITION if data.len() == 25 => {
                let generation = u64::from_le_bytes(take(&mut data)?);
                let seq = u64::from_le_bytes(take(&mut data)?)
                    .try_into()
                    .map_err(|_| Error::Protocol)?;
                let frame = u64::from_le_bytes(take(&mut data)?);
                if data[0] > 1 || generation > self.generation || frame > self.end {
                    return Err(Error::Protocol);
                }
                let event = Event {
                    project: self.outgoing.project,
                    rate: self.outgoing.rate.get(),
                    peer: Peer(self.outgoing.listener),
                    seq,
                    frame,
                    playing: data[0] == 1,
                };
                let now = Instant::now();
                let delivery = if generation == self.generation {
                    self.controller.receive(event, now, now)?
                } else {
                    Delivery::Ignored
                };
                Ok(Update::Position { event, delivery })
            }
            PCM if data.len() == 8 + self.receive_frames * 4 => {
                let monitor = self.monitor.as_mut().ok_or(Error::Protocol)?;
                let seq = u64::from_le_bytes(take(&mut data)?);
                let mut samples = [0.0; input::MAX_FRAMES];
                let pcm = &mut samples[..self.receive_frames];
                for (dest, bytes) in pcm.iter_mut().zip(data.as_chunks::<4>().0) {
                    *dest = f32::from_le_bytes(*bytes);
                }
                let result = monitor.push(Packet {
                    stream: Stream {
                        source: self.outgoing.listener,
                        listener: self.outgoing.source,
                        ..self.outgoing
                    },
                    seq,
                    pcm,
                });
                Ok(Update::Audio { seq, result })
            }
            REVOKE if data.is_empty() && self.monitor.is_some() => {
                self.mute();
                Ok(Update::Revoked)
            }
            _ => Err(Error::Protocol),
        }
    }

    /// Abort pending remote work. Explicitly finish and save any local take.
    pub fn disconnect(&mut self) {
        if self.link.take().is_some() {
            self.local();
            self.mute();
            self.send_frames = 0;
            if let Some(take) = &mut self.take {
                take.revoke();
            }
        }
    }
}
