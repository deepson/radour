// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    PassTable, Plan, bwf,
    input::{Sample, Shared},
    journal,
};
use rtrb::Consumer;
use rustix::fs::{Mode, OFlags, open};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::Ordering::{Acquire, Release},
    thread,
    time::Duration,
};
use tempfile::NamedTempFile;

const CHUNK: usize = 64 * 1024;

/// Reject even dangling destination symlinks before arming. The later
/// persist_noclobber is still required if a file appears during recording.
pub(super) fn fresh_parent(path: &Path) -> io::Result<&Path> {
    let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
    match path.symlink_metadata() {
        Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(dir)
}

pub(super) fn stage(path: &Path, plan: Plan) -> io::Result<NamedTempFile> {
    let dir = fresh_parent(path)?;
    let mut file = tempfile::Builder::new()
        .prefix(".radour-")
        .suffix(".partial")
        .tempfile_in(dir)?;
    bwf::begin(&mut file, plan)?;
    Ok(file)
}

pub(super) struct Outcome {
    pub result: io::Result<()>,
    pub digest: blake3::Hash,
}

pub(super) fn record(
    mut file: impl Write,
    mut queue: Consumer<Sample>,
    channels: usize,
    shared: &Shared,
    mut checkpoints: Option<journal::Checkpoints>,
) -> Outcome {
    let stride = channels * 4;
    let mut digest = blake3::Hasher::new();
    let mut written = 0u64;
    let result = (|| {
        loop {
            // Observe the final producer release *before* checking for
            // queued data. A concurrent Stop may have a last block in flight.
            let closed = shared.closed();
            let frames = (queue.slots() / channels).min(CHUNK / stride);
            if frames == 0 {
                if closed {
                    return file.flush();
                }
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            let chunk = queue.read_chunk(frames * channels).unwrap();
            let (first, second) = chunk.as_slices();
            for bytes in [first.as_flattened(), second.as_flattened()] {
                // write_all cannot tell how much reached disk on ENOSPC.
                // Keep only fully acknowledged frames in the recovery token.
                let mut offset = 0;
                let failure = loop {
                    if offset == bytes.len() {
                        break None;
                    }
                    match file.write(&bytes[offset..]) {
                        Ok(0) => break Some(ErrorKind::WriteZero.into()),
                        Ok(n) => offset += n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e) => break Some(e),
                    }
                };
                let complete = offset / stride;
                digest.update(&bytes[..complete * stride]);
                written += complete as u64;
                let checkpoint = if failure.is_none()
                    && let Some(writer) = &mut checkpoints
                {
                    writer.update(written, &digest)
                } else {
                    Ok(())
                };
                shared.written.store(written, Release);
                if let Some(error) = failure {
                    return Err(error);
                }
                checkpoint?;
            }
            chunk.commit_all();
        }
    })();
    if result.is_err() {
        shared.io_failed.store(true, Release);
        shared.stop();
        if let Some(writer) = &mut checkpoints {
            // Best effort only. Preserve the original I/O error even if
            // this small positional write into the header succeeds.
            let _ = writer.keep_prefix(written, &digest);
        }
    }
    Outcome {
        result,
        digest: digest.finalize(),
    }
}

pub(super) fn open_source(path: &Path) -> io::Result<File> {
    // Avoid even opening a named device, socket or FIFO. Check again on
    // the opened handle and reject symlinks in the final component.
    if !path.symlink_metadata()?.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(file)
}

/// A failed take is never published automatically. The live receipt covers
/// the entire acknowledged prefix. A punched take also has checkpoints.
#[derive(Debug)]
pub struct Recovery {
    path: PathBuf,
    plan: Plan,
    frames: u64,
    digest: Option<blake3::Hash>,
}

impl Recovery {
    pub(super) fn retain(
        mut stage: NamedTempFile,
        plan: Plan,
        shared: &Shared,
        digest: Option<blake3::Hash>,
    ) -> Self {
        stage.disable_cleanup(true);
        Self {
            path: stage.path().to_owned(),
            plan,
            frames: shared.written.load(Acquire),
            digest,
        }
    }

    /// Reopen an abandoned punched .partial file after a process exit.
    /// Uses the newest intact on-disk checkpoint, possibly older than
    /// the in-memory prefix. Refuses an active writer and unverified data.
    pub fn open_pending(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        if path.extension().is_none_or(|s| s != "partial") {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut file = open_source(&path)?;
        file.try_lock_shared()?;
        let (plan, frames, hash) = journal::read(&mut file, false)?;
        Ok(Self {
            path,
            plan,
            frames,
            digest: Some(hash),
        })
    }

    /// Layers are limited to the exact confirmed prefix, including a
    /// partially written final pass when the disk stopped mid-window.
    pub fn passes(&self) -> PassTable {
        self.plan.table(self.frames)
    }

    /// The original, possibly torn, file. Never modified by save_as.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Verified copies can include at most this many complete frames.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Explicit salvage to a new name (possibly on another disk). Rebuild
    /// the header, ignore a torn tail and check the whole prefix against the
    /// worker's BLAKE3 receipt before making any output visible.
    pub fn save_as(&self, destination: impl AsRef<Path>) -> io::Result<()> {
        let expected = self
            .digest
            .filter(|_| self.frames > 0)
            .ok_or(ErrorKind::InvalidData)?;
        let mut src = open_source(&self.path)?;
        let out = copy_prefix(
            &mut src,
            destination.as_ref(),
            self.plan,
            self.frames,
            expected,
        )?;
        out.persist_noclobber(destination).map_err(|e| e.error)?;
        Ok(())
    }
}

/// Keep the same source handle throughout the copy. The caller publishes
/// the sealed stage only after any additional input checks.
pub(super) fn copy_prefix(
    src: &mut File,
    destination: &Path,
    plan: Plan,
    frames: u64,
    expected: blake3::Hash,
) -> io::Result<NamedTempFile> {
    src.seek(SeekFrom::Start(bwf::header_size(plan) as u64))?;
    let mut out = stage(destination, plan)?;
    let mut remaining = frames * u64::from(plan.config.channels) * 4;
    let mut digest = blake3::Hasher::new();
    let mut bytes = vec![0; CHUNK];
    while remaining != 0 {
        let count = remaining.min(CHUNK as u64) as usize;
        src.read_exact(&mut bytes[..count])?;
        digest.update(&bytes[..count]);
        out.write_all(&bytes[..count])?;
        remaining -= count as u64;
    }
    if digest.finalize() != expected {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Recovery source changed",
        ));
    }
    bwf::seal(&mut out, plan, frames, expected)?;
    Ok(out)
}
