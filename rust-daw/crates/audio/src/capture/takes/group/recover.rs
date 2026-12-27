// SPDX-License-Identifier: GPL-3.0-or-later
//! Explicit restart recovery. A group plan is bound to the BWF and both
//! journal receipts. Never infer track assignments from a WAV's channel count.
use super::{ArmSet, Config, Manifest, SOURCE, Track, export};
use crate::capture::takes::{PassLimits, disk, split};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const PLAN: &str = "plan.json";
const MAX_PLAN: u64 = 256 * 1024;

/// Limits for inspection and recovery. Byte counts include audio headers.
/// The small plan and manifest are independently capped at 256 KiB each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GroupLimits {
    pub max_input_bytes: u64,
    pub max_output_bytes: u64,
}

impl Default for GroupLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 64 << 30,
            max_output_bytes: 64 << 30,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupState {
    /// Only a prefix of a .partial is guaranteed.
    Pending,
    /// Complete single BWF after an interrupted or failed publication.
    Ready,
    /// Verified directory with a manifest and one BWF per armed track.
    Published,
}

/// Recovery provenance persists after restart. A pending source is never
/// presented as a completed take, even if its length equals the planned one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restored {
    pub partial: bool,
    pub requested_end: Option<i64>,
    /// Bytes physically present past the verified prefix. Does not include
    /// frames that were never written, or estimate the number lost.
    pub ignored_bytes: u64,
}

impl Restored {
    pub(super) fn validate(&self, start: i64, frames: u64) -> io::Result<()> {
        let n = i64::try_from(frames).map_err(|_| invalid())?;
        let end = start.checked_add(n).ok_or_else(invalid)?;
        if self
            .requested_end
            .is_some_and(|stop| stop < end || (!self.partial && stop != end))
            || (!self.partial && self.ignored_bytes != 0)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Checked inventory. File names refer to the current or prospective
/// published directory. The source remains untouched, even after recovery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GroupInfo {
    pub state: GroupState,
    pub recovered: bool,
    pub partial: bool,
    pub rate: u32,
    pub inputs: u16,
    pub channels: u16,
    pub time_reference: i64,
    pub frames: u64,
    pub end: i64,
    pub requested_end: Option<i64>,
    pub ignored_bytes: u64,
    pub output_bytes: u64,
    pub tracks: Vec<Track>,
    /// Armed tracks only, in the same order as in tracks.
    pub files: Vec<String>,
}

impl GroupInfo {
    fn new(state: GroupState, manifest: &Manifest, arm: &ArmSet) -> io::Result<Self> {
        let restored = manifest.restored.as_ref();
        let frames = i64::try_from(manifest.frames).map_err(|_| invalid())?;
        let end = manifest.start.checked_add(frames).ok_or_else(invalid)?;
        Ok(Self {
            state,
            recovered: restored.is_some() && state == GroupState::Published,
            partial: restored.is_some_and(|r| r.partial),
            rate: manifest.rate,
            inputs: arm.inputs(),
            channels: arm.order().len() as u16,
            time_reference: manifest.start,
            frames: manifest.frames,
            end,
            requested_end: restored.and_then(|r| r.requested_end),
            ignored_bytes: restored.map_or(0, |r| r.ignored_bytes),
            output_bytes: manifest.bytes(arm)?,
            tracks: arm.tracks().to_vec(),
            files: arm.selected().map(|(i, _)| export::file_name(i)).collect(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u8,
    /// Random name assigned at creation. Copied spools need not keep it.
    batch: String,
    inputs: u16,
    tracks: Vec<Track>,
    rate: u32,
    start: i64,
    end: Option<i64>,
}

fn invalid() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        "Invalid or changed recording plan or group source",
    )
}

pub(super) fn save_plan(
    root: &Path,
    arm: &ArmSet,
    config: Config,
    start: i64,
) -> io::Result<(File, blake3::Hash)> {
    let batch = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    let plan = Plan {
        version: 2,
        batch: batch.to_owned(),
        inputs: arm.inputs(),
        tracks: arm.tracks().to_vec(),
        rate: config.rate,
        start,
        end: config.end,
    };
    let bytes = serde_json::to_vec(&plan)?;
    let mut file = export::create(&root.join(PLAN))?;
    file.try_lock()?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok((file, blake3::hash(&bytes)))
}

fn plan_bytes(file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_PLAN + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PLAN {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

// Exactly two entries. There is no "newest" or "first" choice if the
// operator has placed several partial files into one directory.
fn locate(root: &Path) -> io::Result<(PathBuf, bool)> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let mut found = None;
    let mut plan = false;
    for entry in root.read_dir()? {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_file() {
            return Err(invalid());
        }
        if name == PLAN {
            plan = true;
        } else if found.is_none() && name == SOURCE {
            found = Some((entry.path(), true));
        } else if found.is_none()
            && name.as_encoded_bytes().starts_with(b".radour-")
            && name.as_encoded_bytes().ends_with(b".partial")
        {
            found = Some((entry.path(), false));
        } else {
            return Err(invalid());
        }
    }
    found.filter(|_| plan).ok_or_else(invalid)
}

struct Guard {
    _lock: File,
    root: PathBuf,
    path: PathBuf,
    binding: blake3::Hash,
}

impl Guard {
    fn verify(&self) -> io::Result<()> {
        if locate(&self.root)?.0 != self.path
            || blake3::hash(&plan_bytes(&disk::open_source(&self.root.join(PLAN))?)?)
                != self.binding
        {
            return Err(invalid());
        }
        Ok(())
    }
}

struct Spool {
    guard: Guard,
    source: split::Source,
    arm: ArmSet,
    manifest: Manifest,
    info: GroupInfo,
}

impl Spool {
    fn open(root: PathBuf, limits: GroupLimits) -> io::Result<Self> {
        let (path, complete) = locate(&root)?;
        let lock = disk::open_source(&root.join(PLAN))?;
        lock.try_lock_shared()?;
        let bytes = plan_bytes(&lock)?;
        let binding = blake3::hash(&bytes);
        let plan: Plan = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if plan.version != 2 || !plan.batch.starts_with(".radour-group-") {
            return Err(invalid());
        }
        let arm = ArmSet::new(plan.inputs, plan.tracks).map_err(|_| invalid())?;
        let source = split::Source::open(
            &path,
            PassLimits {
                max_input_bytes: limits.max_input_bytes,
                max_passes: 1,
                ..PassLimits::default()
            },
            complete,
        )?;
        let punch = source.info.passes.punch();
        if source.binding() != Some(binding)
            || source.info.rate != plan.rate
            || usize::from(source.info.channels) != arm.order().len()
            || punch.start != plan.start
            || punch.end != plan.end
            || punch.repeat_every.is_some()
        {
            return Err(invalid());
        }
        let frames = source.info.passes.frames();
        let bytes = frames
            .checked_mul(u64::from(source.info.channels) * 4)
            .and_then(|n| n.checked_add(source.payload_start()))
            .ok_or_else(invalid)?;
        let ignored_bytes = source
            .file
            .metadata()?
            .len()
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        let restored = Restored {
            partial: !complete,
            requested_end: plan.end,
            ignored_bytes,
        };
        restored.validate(plan.start, frames)?;
        let mut manifest = Manifest::empty(&arm, plan.rate, plan.start, frames);
        manifest.restored = Some(restored);
        let state = if complete {
            GroupState::Ready
        } else {
            GroupState::Pending
        };
        let info = GroupInfo::new(state, &manifest, &arm)?;
        let guard = Guard {
            _lock: lock,
            root,
            path,
            binding,
        };
        guard.verify()?;
        source.unchanged()?;
        Ok(Self {
            guard,
            source,
            arm,
            manifest,
            info,
        })
    }
}

/// Inspect a published group or a stopped private spool. Reads and verifies
/// all relevant audio, without opening a device, changing a file or importing.
pub fn list_group(directory: impl AsRef<Path>, limits: GroupLimits) -> io::Result<GroupInfo> {
    let root = std::path::absolute(directory)?;
    if !root.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    if root.join(export::MANIFEST).try_exists()? {
        let manifest = Manifest::read_limited(&root, limits.max_input_bytes)?;
        return GroupInfo::new(GroupState::Published, &manifest, &manifest.arming()?);
    }
    Ok(Spool::open(root, limits)?.info)
}

/// Explicitly salvage the verified prefix (or a retained full take) into
/// a fresh directory. Source plan, audio and any unverified tail are kept.
pub fn recover_group(
    directory: impl AsRef<Path>,
    destination: impl AsRef<Path>,
    limits: GroupLimits,
) -> io::Result<GroupInfo> {
    if !cfg!(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )) {
        return Err(ErrorKind::Unsupported.into());
    }
    let root = std::path::absolute(directory)?;
    let dest = std::path::absolute(destination)?;
    let parent = disk::fresh_parent(&dest)?;
    if parent.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Output must be outside the source directory",
        ));
    }
    let Spool {
        guard,
        mut source,
        arm,
        manifest,
        mut info,
    } = Spool::open(root, limits)?;
    if info.output_bytes > limits.max_output_bytes {
        return Err(ErrorKind::FileTooLarge.into());
    }
    export::stage_output(
        &mut source,
        &arm,
        manifest,
        &dest,
        export::render,
        |stage, path| {
            guard.verify()?;
            split::publish(stage, path)
        },
    )?;
    info.state = GroupState::Published;
    info.recovered = true;
    Ok(info)
}
