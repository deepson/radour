// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Config, bwf,
    input::{Sample, Shared},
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
pub(super) fn stage(path: &Path, config: Config) -> io::Result<NamedTempFile> {
    let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
    match path.symlink_metadata() {
        Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut file = tempfile::Builder::new()
        .prefix(".radour-")
        .suffix(".partial")
        .tempfile_in(dir)?;
    bwf::begin(&mut file, config)?;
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
                shared.written.store(written, Release);
                if let Some(error) = failure {
                    return Err(error);
                }
            }
            chunk.commit_all();
        }
    })();
    if result.is_err() {
        shared.io_failed.store(true, Release);
        shared.stop();
    }
    Outcome {
        result,
        digest: digest.finalize(),
    }
}

/// A failed take is never published automatically. Keep the staging file
/// and a receipt for its confirmed prefix. The receipt is process-local.
#[derive(Debug)]
pub struct Recovery {
    path: PathBuf,
    config: Config,
    frames: u64,
    digest: Option<blake3::Hash>,
}

impl Recovery {
    pub(super) fn retain(
        mut stage: NamedTempFile,
        config: Config,
        shared: &Shared,
        digest: Option<blake3::Hash>,
    ) -> Self {
        stage.disable_cleanup(true);
        Self {
            path: stage.path().to_owned(),
            config,
            frames: shared.written.load(Acquire),
            digest,
        }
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
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let mut src = File::from(open(&self.path, flags, Mode::empty())?);
        if !src.metadata()?.is_file() {
            return Err(ErrorKind::InvalidData.into());
        }
        src.seek(SeekFrom::Start(bwf::HEADER as u64))?;
        let mut out = stage(destination.as_ref(), self.config)?;
        let mut remaining = self.frames * u64::from(self.config.channels) * 4;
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
        bwf::seal(&mut out, self.config, self.frames)?;
        out.persist_noclobber(destination).map_err(|e| e.error)?;
        Ok(())
    }
}
