// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio tracks sharing an input clock, one bounded queue and one take.
//!
//! Arm and prepare off the audio thread. During capture keep sending the
//! entire physical input bus, in its original order, to the returned Input.
//! Only enabled track channels enter the queue. After Stop a worker can call
//! finish to verify and atomically publish a directory of track BWF files.
//! Parent directories must be stable and trusted throughout these operations.
mod arm;
mod export;
mod recover;

use super::{Config, Failure, Input, Progress, Punch, Recorder, disk, start_bound};
pub use arm::{ArmReport, ArmSet, Track};
pub use export::{Manifest, TrackFile};
pub use recover::{GroupInfo, GroupLimits, GroupState, Restored, list_group, recover_group};
use std::{
    fmt,
    fs::{File, Permissions},
    io::{self, ErrorKind},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const SOURCE: &str = "capture.wav";

// Do not rely on the last close. A concurrent fork can retain a duplicate
// of the plan descriptor and keep a finished group locked until exec.
struct PlanLock(File);

impl Drop for PlanLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Only this controller borrows the selection. The input can move to a
/// different thread without retaining a reference to UI state.
pub struct GroupRecorder<'a> {
    recorder: Recorder,
    spool: TempDir,
    _plan_lock: PlanLock,
    arm: &'a ArmSet,
    dest: PathBuf,
}

/// Successful publication of every selected track.
#[derive(Debug)]
pub struct GroupTake {
    pub path: PathBuf,
    pub manifest: Manifest,
    pub progress: Progress,
}

/// No batch was published in either case. Only a *complete* take can
/// retry publication. An interrupted take requires explicit salvage.
#[derive(Debug)]
pub enum GroupFailure {
    /// A retained prefix, if present, is packed in selected track order.
    /// Its directory also contains plan.json for channel identification.
    Capture(Box<Failure>),
    Publication(Box<PublicationFailure>),
}

#[derive(Debug)]
pub struct PublicationFailure {
    pub error: io::Error,
    pub progress: Progress,
    directory: PathBuf,
    captured: Captured,
}

#[derive(Debug)]
struct Captured {
    arm: ArmSet,
    rate: u32,
    window: std::ops::Range<i64>,
    digest: blake3::Hash,
}

impl PublicationFailure {
    /// Private retained directory with plan.json and capture.wav. The
    /// caller decides when to remove it, including after a successful retry.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Recheck the packed source against the original disk worker's
    /// digest and publish to a fresh destination in a trusted directory.
    pub fn retry(&self, dest: impl AsRef<Path>) -> io::Result<GroupTake> {
        let path = std::path::absolute(dest)?;
        let manifest = export::publish(&self.directory.join(SOURCE), &self.captured, &path)?;
        Ok(GroupTake {
            path,
            manifest,
            progress: self.progress,
        })
    }
}

impl fmt::Display for GroupFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capture(failure) => write!(f, "Group capture failed: {failure}"),
            Self::Publication(failure) => write!(
                f,
                "Group publication failed: {} (complete recording retained at {})",
                failure.error,
                failure.directory.display()
            ),
        }
    }
}

impl std::error::Error for GroupFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Capture(failure) => Some(&failure.error),
            Self::Publication(failure) => Some(&failure.error),
        }
    }
}

/// Config::channels is the physical bus width. The configuration and the
/// packed queue width must both satisfy Config's resource bounds. Capture
/// begins with the first block and ends at Config::end or a manual Stop.
pub fn start(
    path: impl AsRef<Path>,
    config: Config,
    arm: &ArmSet,
) -> io::Result<(GroupRecorder<'_>, Input)> {
    start_with(
        path.as_ref(),
        config,
        arm,
        config.start,
        |file, packed, order, binding| {
            let (recorder, mut input) = start_bound(
                &file,
                packed,
                Punch {
                    start: config.start,
                    end: config.end,
                    repeat_every: None,
                },
                Some(binding),
            )?;
            input.select_ports(config.channels, &order);
            Ok((recorder, input))
        },
    )
}

/// Finite punch with one shared latency. All constraints and Stop rules
/// of [super::start_aligned] apply, including feeding the input tail.
pub fn start_aligned(
    path: impl AsRef<Path>,
    config: Config,
    arm: &ArmSet,
    punch_in: i64,
    alignment: super::Alignment,
) -> io::Result<(GroupRecorder<'_>, super::AlignedInput)> {
    start_with(
        path.as_ref(),
        config,
        arm,
        punch_in,
        |file, packed, order, binding| {
            let (recorder, mut input) = super::aligned::start_aligned_with(
                &file,
                packed,
                punch_in,
                alignment,
                Some(binding),
            )?;
            input.select_ports(config.channels, &order);
            Ok((recorder, input))
        },
    )
}

fn start_with<'a, T>(
    path: &Path,
    config: Config,
    arm: &'a ArmSet,
    first: i64,
    prepare: impl FnOnce(PathBuf, Config, Vec<u16>, blake3::Hash) -> io::Result<(Recorder, T)>,
) -> io::Result<(GroupRecorder<'a>, T)> {
    if !cfg!(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )) {
        return Err(ErrorKind::Unsupported.into());
    }
    config.validate()?;
    let order = arm.order();
    if config.channels != arm.inputs() || order.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "No tracks armed or input bus mismatch",
        ));
    }
    let dest = std::path::absolute(path)?;
    let parent = disk::fresh_parent(&dest)?;
    let spool = tempfile::Builder::new()
        .prefix(".radour-group-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let (lock, binding) = recover::save_plan(spool.path(), arm, config, first)?;
    File::open(spool.path())?.sync_all()?;
    let packed = Config {
        channels: order.len() as u16,
        ..config
    };
    let (recorder, input) = prepare(spool.path().join(SOURCE), packed, order, binding)?;
    Ok((
        GroupRecorder {
            recorder,
            spool,
            _plan_lock: PlanLock(lock),
            arm,
            dest,
        },
        input,
    ))
}

impl GroupRecorder<'_> {
    pub fn request_stop(&self) {
        self.recorder.request_stop();
    }

    pub fn progress(&self) -> Progress {
        self.recorder.progress()
    }

    /// Cancel off the audio thread. No batch or recovery file is kept.
    pub fn abort(self) -> io::Result<()> {
        self.recorder.abort()?;
        self.spool.close()
    }

    /// Wait for the disk worker and verify every file before publishing.
    /// Dropping instead of finishing cancels all tracks.
    pub fn finish(self) -> Result<GroupTake, GroupFailure> {
        let (take, digest) = match self.recorder.finish_with_digest() {
            Ok(complete) => complete,
            Err(failure) => {
                if failure.partial.is_some() {
                    let _ = self.spool.keep();
                }
                return Err(GroupFailure::Capture(failure));
            }
        };
        let captured = Captured {
            arm: self.arm.clone(),
            rate: take.config.rate,
            window: take.config.start..take.config.start + take.progress.written as i64,
            digest,
        };
        let progress = take.progress;
        match export::publish(&take.path, &captured, &self.dest) {
            Ok(manifest) => Ok(GroupTake {
                path: self.dest,
                manifest,
                progress,
            }),
            Err(error) => Err(GroupFailure::Publication(Box::new(PublicationFailure {
                error,
                progress,
                directory: self.spool.keep(),
                captured,
            }))),
        }
    }
}

#[test]
fn inherited_plan_descriptor_excludes_only_while_recording() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("batch");
    let arm = ArmSet::new(
        1,
        vec![Track {
            id: "in".into(),
            inputs: vec![0],
            armed: true,
            record_safe: false,
        }],
    )
    .unwrap();
    let config = Config {
        channels: 1,
        rate: 48000,
        start: 0,
        end: None,
        max_block: 4,
        queue_frames: 8,
    };
    let (recorder, mut input) = start(&dest, config, &arm).unwrap();
    let inherited = recorder._plan_lock.0.try_clone().unwrap();
    let spool = recorder.spool.path().to_owned();
    input.push_interleaved(0, &[0.25; 4]).unwrap();
    assert_eq!(
        list_group(&spool, GroupLimits::default())
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
    std::fs::create_dir(&dest).unwrap();
    assert!(matches!(
        recorder.finish(),
        Err(GroupFailure::Publication(_))
    ));
    assert_eq!(
        list_group(spool, GroupLimits::default()).unwrap().state,
        GroupState::Ready
    );
    drop(inherited);
}
