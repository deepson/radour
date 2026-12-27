// SPDX-License-Identifier: GPL-3.0-or-later
//! Device-independent, single-clock multichannel Float32 BWF recording.
//!
//! Prepare a fresh [Recorder] and [Input] off-thread with [start]. Move the
//! input into the driver. Supply absolute, consecutive frame positions and
//! already aligned channels. Only the push methods and [Input::xrun] run in
//! the audio callback. Request Stop before releasing the driver. Then use
//! [Recorder::finish] on a worker and only import a successful [Take].
//! An implicit recorder drop aborts the take. An unexpected input drop
//! latches a disconnect. Neither path publishes a file.

mod aligned;
mod bwf;
mod disk;
pub mod group;
mod input;
#[cfg(target_os = "linux")]
pub mod jack;
mod journal;
mod punch;
mod split;
#[cfg(test)]
mod tests;

pub use aligned::{AlignedInput, Alignment, LatencyUpdate, start_aligned};
pub use disk::Recovery;
pub use input::Input;
use input::Shared;
use punch::Plan;
pub use punch::{Pass, PassTable, Punch};
pub use split::{PassInfo, PassLimits, list_passes, recover_passes, split_passes};
use std::{
    fmt,
    fs::File,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Config {
    /// 8,000 through 384,000 Hz.
    pub rate: u32,
    /// 1 through 64 physical inputs, kept in supplied order.
    pub channels: u16,
    /// Absolute position at the start of the first input block. Never
    /// wrap this clock back to the beginning of a loop.
    pub start: i64,
    /// Optional hard exclusive stop on the unrolled input clock. For a
    /// free manual Stop (including a partial lap) leave this unset.
    pub end: Option<i64>,
    /// Maximum callback length in frames, at most 65,536.
    pub max_block: usize,
    /// At least max_block. The whole PCM queue is limited to 64 MiB.
    pub queue_frames: usize,
}

impl Config {
    fn validate(self) -> io::Result<()> {
        if !(8000..=384000).contains(&self.rate)
            || !(1..=64).contains(&self.channels)
            || self.start < 0
            || self.end.is_some_and(|end| end <= self.start)
            || !(1..=65536).contains(&self.max_block)
            || self.queue_frames < self.max_block
            || self.queue_frames > 16 * 1024 * 1024 / usize::from(self.channels)
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum InputError {
    /// No more input expected. Read [Recorder::progress] for the first fault.
    Stopped = 0,
    /// Empty, oversized or uneven block, or the wrong channel count.
    Shape,
    /// Non-finite or beyond the mono capture guard of ±32.
    Sample,
    /// The entire block would not fit.
    Overrun,
    /// Gap, duplicate or unrepresentable next position.
    Discontinuity,
    /// An explicit driver report.
    Xrun,
    /// Input dropped while still armed, or the backend shut down.
    Disconnected,
    /// The driver invalidated its clock during capture.
    ClockChanged,
    /// No progress before the driver's watchdog expired.
    Stalled,
}

/// The first rejected block closes admission for the rest of the take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Loss {
    pub cause: InputError,
    /// First missing absolute position, before any rejected data.
    pub expected: i64,
    /// Callback timestamp, or expected if unavailable.
    pub observed: i64,
    /// Rejected block length (first plane for malformed input), or the
    /// reported xrun length. Zero if unknown. Later callbacks are ignored.
    pub frames: usize,
}

/// Live counters are individual atomic snapshots. The final report is stable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    /// Input clock advancement, including pre-roll and gaps between windows.
    pub received: u64,
    /// Frames accepted on the audio thread, including queued frames.
    pub accepted: u64,
    /// Whole frames acknowledged by write(). Durability needs final sync.
    pub written: u64,
    /// Largest queue occupancy sampled at reservation, including that block.
    pub high_water: usize,
    pub stopping: bool,
    pub io_failed: bool,
    pub loss: Option<Loss>,
}

#[derive(Debug)]
pub struct Take {
    pub path: PathBuf,
    pub config: Config,
    pub progress: Progress,
    pub passes: PassTable,
}

#[derive(Debug)]
pub struct Failure {
    pub error: io::Error,
    /// Exclusive end of the acknowledged prefix on the original timeline.
    /// On a sync or publication error even this prefix needs verification.
    pub prefix_end: i64,
    pub progress: Progress,
    /// No automatic import. Use [Recovery::save_as] only by explicit choice.
    pub partial: Option<Recovery>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({} of {} accepted frames written, prefix ends at {})",
            self.error, self.progress.written, self.progress.accepted, self.prefix_end
        )?;
        if let Some(loss) = self.progress.loss {
            write!(f, ", {:?} at frame {}", loss.cause, loss.expected)?;
        }
        if let Some(file) = &self.partial {
            write!(f, ", partial file {}", file.path().display())?;
        }
        Ok(())
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Controller. Finalization, abort and drop may wait for disk I/O.
pub struct Recorder {
    plan: Plan,
    path: PathBuf,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<disk::Outcome>>,
    stage: Option<NamedTempFile>,
}

/// Prepare all resources and spawn one disk worker. The destination must
/// be a fresh name in an existing, trusted directory, stable for the take.
pub fn start(path: impl AsRef<Path>, config: Config) -> io::Result<(Recorder, Input)> {
    start_with(path.as_ref(), config, None, |file| file)
}

/// Capture only the selected windows in one BWF with an embedded pass
/// table. The first accepted sample is punch.start. Use Input::next_frame
/// for the next unrolled input position, even when the last push wrote 0.
pub fn start_punched(
    path: impl AsRef<Path>,
    config: Config,
    punch: Punch,
) -> io::Result<(Recorder, Input)> {
    start_with(path.as_ref(), config, Some(punch), |file| file)
}

fn start_with<W: Write + Send + 'static>(
    path: &Path,
    config: Config,
    window: Option<Punch>,
    wrap: impl FnOnce(File) -> W,
) -> io::Result<(Recorder, Input)> {
    start_plan(path, Plan::new(config, window)?, wrap)
}

fn start_bound(
    path: &Path,
    config: Config,
    punch: Punch,
    binding: Option<blake3::Hash>,
) -> io::Result<(Recorder, Input)> {
    let mut plan = Plan::new(config, Some(punch))?;
    plan.group = binding;
    start_plan(path, plan, |file| file)
}

fn start_plan<W: Write + Send + 'static>(
    path: &Path,
    plan: Plan,
    wrap: impl FnOnce(File) -> W,
) -> io::Result<(Recorder, Input)> {
    let config = plan.config;
    let path = std::path::absolute(path)?;
    let stage = disk::stage(&path, plan)?;
    let checkpoints = journal::Checkpoints::new(plan, stage.as_file())?;
    let file = wrap(stage.as_file().try_clone()?);
    let shared = Arc::new(Shared::default());
    let (input, queue) = Input::prepare(plan, shared.clone());
    let status = shared.clone();
    let worker = thread::Builder::new()
        .name("radour-bwf".into())
        .spawn(move || {
            disk::record(
                file,
                queue,
                usize::from(config.channels),
                &status,
                checkpoints,
            )
        })?;
    Ok((
        Recorder {
            plan,
            path,
            shared,
            worker: Some(worker),
            stage: Some(stage),
        },
        input,
    ))
}

impl Recorder {
    /// Stop at a block boundary. At most the in-flight block can complete.
    pub fn request_stop(&self) {
        self.shared.stop();
    }

    pub fn progress(&self) -> Progress {
        self.shared.progress(self.plan.config)
    }

    /// Cancel and remove the temporary file. No destination is created.
    pub fn abort(mut self) -> io::Result<()> {
        self.shutdown();
        self.stage.take().unwrap().close()
    }

    fn shutdown(&mut self) -> Option<disk::Outcome> {
        self.request_stop();
        let outcome = self.worker.take()?.join().ok();
        // On an I/O fault the disk thread may exit during a callback.
        while !self.shared.closed() {
            thread::sleep(Duration::from_millis(1));
        }
        outcome
    }

    /// Drain all accepted frames, seal and check the header, then publish
    /// without overwriting an existing file. Always call off the audio thread.
    pub fn finish(self) -> Result<Take, Box<Failure>> {
        self.finish_with_digest().map(|(take, _)| take)
    }

    /// Keep the writer's PCM digest private. A group uses it to reject
    /// substituted packed files, even if they are otherwise valid takes.
    fn finish_with_digest(mut self) -> Result<(Take, blake3::Hash), Box<Failure>> {
        let outcome = self.shutdown();
        let mut stage = self.stage.take().unwrap();
        let mut progress = self.progress();
        let digest = outcome.as_ref().map(|o| o.digest);
        let mut result =
            outcome.map_or_else(|| Err(io::Error::other("BWF worker failed")), |o| o.result);
        if let Some(hash) = digest
            && result.is_ok()
            && progress.written != 0
        {
            result = bwf::seal(&mut stage, self.plan, progress.written, hash);
        }
        if result.is_err() {
            progress.io_failed = true;
        } else if progress.loss.is_some() {
            result = Err(io::Error::new(
                ErrorKind::InvalidData,
                "Capture interrupted",
            ));
        } else if progress.accepted == 0
            || progress.written != progress.accepted
            || (self.plan.config.end.is_some()
                && self.plan.stop != Some(self.plan.config.start + progress.received as i64))
        {
            result = Err(io::Error::new(
                ErrorKind::UnexpectedEof,
                "Incomplete capture",
            ));
        }
        let error = match result {
            Err(error) => error,
            Ok(()) => match stage.persist_noclobber(&self.path) {
                Ok(published) => {
                    // A concurrent fork can keep the open file description
                    // alive past close. Release only after final publication.
                    if self.plan.journal {
                        let _ = published.unlock();
                    }
                    return Ok((
                        Take {
                            path: self.path.clone(),
                            config: self.plan.config,
                            passes: self.plan.table(progress.written),
                            progress,
                        },
                        digest.expect("successful disk worker"),
                    ));
                }
                Err(e) => {
                    stage = e.file;
                    progress.io_failed = true;
                    e.error
                }
            },
        };
        // The worker has joined and no more changes to the prefix are possible.
        if self.plan.journal {
            let _ = stage.as_file().unlock();
        }
        let partial = (progress.written != 0 || progress.io_failed)
            .then(|| Recovery::retain(stage, self.plan, &self.shared, digest));
        Err(Box::new(Failure {
            error,
            prefix_end: self.plan.prefix_end(progress.written),
            progress,
            partial,
        }))
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown();
    }
}
