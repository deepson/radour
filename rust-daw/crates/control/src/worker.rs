// SPDX-License-Identifier: GPL-3.0-or-later
//! One asynchronous owner of an Engine. Keep Worker on the UI thread.
//! Drain try_event from the UI's existing frame loop. No callbacks or timers.
use crate::engine::{Engine, Error, Snapshot, Transport, Version, copy_session};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread;

pub const CAPACITY: usize = 16;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Unique before the engine handshake, including attempts to reopen the same copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkerId(u64);

#[derive(Debug)]
pub enum Command {
    Snapshot,
    Seek(i64),
    Play,
    Stop,
    SetGain { track: String, gain: f64 },
    UndoGain,
    RedoGain,
    Save,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmitError {
    WrongWorker,
    Opening,
    Full,
    Closed,
}

#[derive(Debug)]
pub enum State {
    Snapshot(Snapshot),
    Transport {
        version: Version,
        transport: Transport,
    },
}

#[derive(Debug)]
pub enum Update {
    Opened {
        copy: PathBuf,
        snapshot: Snapshot,
    },
    Reply {
        ticket: u64,
        result: Result<State, Error>,
    },
    Position {
        version: Version,
        transport: Transport,
    },
    /// The engine process has been reaped. All remaining tickets are invalid.
    Closed(Result<(), Error>),
}

#[derive(Debug)]
pub struct Event {
    pub worker: WorkerId,
    pub update: Update,
}

enum Job {
    Publish,
    Run(u64, Command),
    Poll,
}

/// Single consumer. Each accepted command holds credit until its reply is read,
/// bounding even the backlog of snapshots while rendering is suspended.
pub struct Worker {
    id: WorkerId,
    jobs: Option<SyncSender<Job>>,
    events: Receiver<Update>,
    cancelled: Arc<AtomicBool>,
    ready: bool,
    ended: bool,
    next: u64,
    outstanding: usize,
    reserved_stop: Option<u64>,
    polling: bool,
}

impl Worker {
    /// Open an existing private copy. No file copying or engine IPC on the caller.
    pub fn open(host: PathBuf, copy: PathBuf) -> io::Result<Self> {
        Self::spawn(host, copy, None)
    }

    /// Copy a closed session and open it. A new copy becomes persistent only
    /// when the UI receives Opened. Cancellation never removes an existing copy.
    pub fn copy_and_open(host: PathBuf, source: PathBuf, parent: PathBuf) -> io::Result<Self> {
        Self::spawn(host, source, Some(parent))
    }

    fn spawn(host: PathBuf, path: PathBuf, parent: Option<PathBuf>) -> io::Result<Self> {
        let id = WorkerId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        // Extra slots for Publish, one Stop, and one coalesced position read.
        let (jobs, input) = mpsc::sync_channel(CAPACITY + 3);
        // At most CAPACITY replies, reserved Stop, Position, and the terminal event.
        // Opened must be consumed before the first command can be submitted.
        let (output, events) = mpsc::sync_channel(CAPACITY + 3);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        thread::Builder::new()
            .name("daw-session".into())
            .spawn(move || {
                let result = run(host, path, parent, input, &output, &flag);
                let _ = output.send(Update::Closed(result));
            })?;
        Ok(Self {
            id,
            jobs: Some(jobs),
            events,
            cancelled,
            ready: false,
            ended: false,
            next: 1,
            outstanding: 0,
            reserved_stop: None,
            polling: false,
        })
    }

    pub fn id(&self) -> WorkerId {
        self.id
    }

    fn check(&self, id: WorkerId) -> Result<(), SubmitError> {
        if id != self.id {
            Err(SubmitError::WrongWorker)
        } else if self.jobs.is_none() {
            Err(SubmitError::Closed)
        } else if !self.ready {
            Err(SubmitError::Opening)
        } else {
            Ok(())
        }
    }

    fn enqueue(&self, job: Job) -> Result<(), SubmitError> {
        self.jobs
            .as_ref()
            .ok_or(SubmitError::Closed)?
            .try_send(job)
            .map_err(|e| match e {
                TrySendError::Full(_) => SubmitError::Full,
                TrySendError::Disconnected(_) => SubmitError::Closed,
            })
    }

    /// Use the ID captured by the originating view, including for delayed actions.
    /// Commands run in FIFO order against the previous confirmed edit revision.
    pub fn submit(&mut self, id: WorkerId, command: Command) -> Result<u64, SubmitError> {
        self.check(id)?;
        let reserve = self.outstanding == CAPACITY;
        if reserve && (!matches!(command, Command::Stop) || self.reserved_stop.is_some()) {
            return Err(SubmitError::Full);
        }
        let ticket = self.next;
        self.enqueue(Job::Run(ticket, command))?;
        self.next += 1;
        if reserve {
            self.reserved_stop = Some(ticket);
        } else {
            self.outstanding += 1;
        }
        Ok(ticket)
    }

    /// False means the previous read is queued, executing or still unread.
    pub fn request_position(&mut self, id: WorkerId) -> Result<bool, SubmitError> {
        self.check(id)?;
        if self.polling {
            return Ok(false);
        }
        self.enqueue(Job::Poll)?;
        self.polling = true;
        Ok(true)
    }

    /// Nonblocking. A close invalidates even already buffered snapshots and replies.
    pub fn try_event(&mut self) -> Option<Event> {
        while !self.ended {
            let update = match self.events.try_recv() {
                Ok(update) => update,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Update::Closed(Err(Error::Closed)),
            };
            match &update {
                Update::Closed(_) => {
                    self.jobs.take();
                    self.ended = true;
                }
                _ if self.jobs.is_none() => continue,
                Update::Opened { .. } => {
                    if self.enqueue(Job::Publish).is_err() {
                        self.close();
                        continue;
                    }
                    self.ready = true;
                }
                Update::Position { .. } => self.polling = false,
                Update::Reply { ticket, .. } => {
                    if self.reserved_stop == Some(*ticket) {
                        self.reserved_stop = None;
                    } else {
                        self.outstanding -= 1;
                    }
                }
            }
            return Some(Event {
                worker: self.id,
                update,
            });
        }
        None
    }

    /// Also cancels opening. No queue slot or synchronous wait is needed.
    /// A synchronous copy or engine operation already in progress may finish.
    pub fn close(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.jobs.take();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.close();
    }
}

fn run(
    host: PathBuf,
    path: PathBuf,
    parent: Option<PathBuf>,
    jobs: Receiver<Job>,
    events: &SyncSender<Update>,
    cancelled: &AtomicBool,
) -> Result<(), Error> {
    let closing = || cancelled.load(Ordering::Acquire);
    if closing() {
        return Ok(());
    }
    // This guard only owns a freshly generated private staging directory.
    // It outlives Engine, so cancellation cannot delete files under an active session.
    let staging = if let Some(parent) = parent {
        let parent = parent.canonicalize()?;
        // Reject this before creating even a temporary directory in the source.
        if path
            .canonicalize()?
            .parent()
            .is_some_and(|src| parent.starts_with(src))
        {
            return Err(io::Error::other("destination inside source session").into());
        }
        Some(
            tempfile::Builder::new()
                .prefix("dawlab-session-")
                .tempdir_in(parent)?,
        )
    } else {
        None
    };
    let copy = match &staging {
        Some(dir) => copy_session(&path, dir.path())?,
        None => path.canonicalize()?,
    };
    if closing() {
        return Ok(());
    }
    let mut engine = Engine::open(&host, &copy)?;
    if closing() {
        return engine.close();
    }
    let snapshot = engine.snapshot()?;
    let mut version = snapshot.version.clone();
    if closing()
        || events.send(Update::Opened { copy, snapshot }).is_err()
        || !matches!(jobs.recv(), Ok(Job::Publish))
    {
        return engine.close();
    }
    if let Some(dir) = staging {
        let _ = dir.keep();
    }

    while let Ok(job) = jobs.recv() {
        if closing() {
            break;
        }
        let update = match job {
            Job::Publish => return Err(Error::Protocol),
            Job::Poll => Update::Position {
                version: version.clone(),
                transport: engine.transport()?,
            },
            Job::Run(ticket, command) => {
                let result = execute(&mut engine, &version, command);
                match result {
                    Ok(State::Snapshot(ref state)) => version = state.version.clone(),
                    Ok(State::Transport { .. }) => {}
                    // Never rebase queued edits across a revision conflict or disconnection.
                    Err(Error::Rejected {
                        ref code,
                        version: ref current,
                    }) if *current == version
                        && !matches!(code.as_str(), "stale" | "activation") => {}
                    Err(error) => return Err(error),
                }
                Update::Reply { ticket, result }
            }
        };
        if closing() || events.send(update).is_err() {
            break;
        }
    }
    // session.close itself requests Stop, waits for the transport, then tears down the host.
    engine.close()
}

fn execute(engine: &mut Engine, v: &Version, command: Command) -> Result<State, Error> {
    let transport = match command {
        Command::Snapshot => return engine.snapshot().map(State::Snapshot),
        Command::SetGain { track, gain } => {
            return engine.set_gain(v, &track, gain).map(State::Snapshot);
        }
        Command::UndoGain => return engine.undo_gain(v).map(State::Snapshot),
        Command::RedoGain => return engine.redo_gain(v).map(State::Snapshot),
        Command::Save => return engine.save(v).map(State::Snapshot),
        Command::Seek(sample) => engine.seek(v, sample)?,
        Command::Play => engine.play(v)?,
        Command::Stop => engine.stop()?,
    };
    Ok(State::Transport {
        version: v.clone(),
        transport,
    })
}
