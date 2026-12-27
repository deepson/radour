// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline operations on captured passes. Use stable, trusted parent
//! directories. Never publish a partial batch or replace an existing name.
use super::{Pass, PassTable, Plan, bwf, disk, journal};
use crate::wave::{
    Encoding, WaveLayout,
    writer::{Spec, WaveWriter},
};
use std::{
    fs::{File, Metadata, OpenOptions, Permissions},
    io::{self, ErrorKind},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

/// Limits are inclusive. Byte counts include headers, not filesystem
/// allocation overhead. Listing checks the input and pass count only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassLimits {
    pub max_input_bytes: u64,
    pub max_output_bytes: u64,
    pub max_passes: u64,
}

impl Default for PassLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 64 << 30,
            max_output_bytes: 64 << 30,
            max_passes: 1024,
        }
    }
}

/// A checked inventory, with constant storage even for many short loops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PassInfo {
    pub rate: u32,
    pub channels: u16,
    pub passes: PassTable,
}

impl Pass {
    /// Stable one-based filename. Pass indices themselves are zero-based.
    pub fn file_name(&self) -> String {
        format!("pass-{:04}.wav", u128::from(self.index) + 1)
    }
}

impl PassInfo {
    fn spec(self, pass: &Pass) -> Spec {
        Spec {
            rate: self.rate,
            channels: self.channels,
            frames: pass.source.end - pass.source.start,
            encoding: Encoding::F32,
            time_reference: Some(pass.timeline.start as u64),
            tpdf_seed: None,
        }
    }

    /// Exact aggregate size of the split BWF files, including RF64 headers.
    pub fn split_bytes(self) -> io::Result<u64> {
        // Only the last window can be shorter, so no need to enumerate.
        let mut passes = self.passes.iter();
        let Some(last) = passes.next_back() else {
            return Ok(0);
        };
        let tail = self.spec(&last).file_bytes()?;
        let Some(first) = passes.next() else {
            return Ok(tail);
        };
        self.spec(&first)
            .file_bytes()?
            .checked_mul(last.index)
            .and_then(|n| n.checked_add(tail))
            .ok_or_else(|| ErrorKind::FileTooLarge.into())
    }
}

fn check_output(bytes: u64, limits: PassLimits) -> io::Result<()> {
    if bytes > limits.max_output_bytes {
        return Err(io::Error::new(
            ErrorKind::FileTooLarge,
            "Capture exceeds output byte limit",
        ));
    }
    Ok(())
}

// A controlled failure can leave a correctly sealed prefix in a pending
// file. A good checksum alone is not consent to treat it as a final take.
fn pending_name(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().ends_with(b".partial"))
}

// The source stays open and shared-locked from validation to publication.
// Recheck identity and change time to catch writers ignoring the lock.
pub(super) struct Source {
    path: PathBuf,
    pub(super) file: File,
    original: Metadata,
    pub(super) info: PassInfo,
    plan: Plan,
    pub(super) hash: blake3::Hash,
}

impl Source {
    pub(super) fn open(path: &Path, limits: PassLimits, finalized: bool) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        if finalized && pending_name(&path) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Recover pending take first",
            ));
        }
        if !finalized && !pending_name(&path) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Expected a .partial file",
            ));
        }
        let mut file = disk::open_source(&path)?;
        file.try_lock_shared()?;
        let original = file.metadata()?;
        if original.len() > limits.max_input_bytes {
            return Err(io::Error::new(
                ErrorKind::FileTooLarge,
                "Capture exceeds input byte limit",
            ));
        }
        let (plan, frames, hash) =
            journal::read_limited(&mut file, finalized, original.len(), limits.max_passes)?;
        let info = PassInfo {
            rate: plan.config.rate,
            channels: plan.config.channels,
            passes: plan.table(frames),
        };
        let source = Self {
            path,
            file,
            original,
            info,
            plan,
            hash,
        };
        source.unchanged()?;
        Ok(source)
    }

    pub(super) fn payload_start(&self) -> u64 {
        bwf::header_size(self.plan) as u64
    }

    pub(super) fn binding(&self) -> Option<blake3::Hash> {
        self.plan.group
    }

    pub(super) fn unchanged(&self) -> io::Result<()> {
        let now = self.path.symlink_metadata()?;
        let before = &self.original;
        if now.dev() != before.dev()
            || now.ino() != before.ino()
            || now.len() != before.len()
            || now.ctime() != before.ctime()
            || now.ctime_nsec() != before.ctime_nsec()
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Capture source changed",
            ));
        }
        Ok(())
    }
}

/// Check the finalized Radour header, schedule, complete PCM and checksum.
/// Use recover_passes first for any .partial, even a sealed prefix.
/// This reads the entire input on a worker, never on an audio thread.
pub fn list_passes(file: impl AsRef<Path>, limits: PassLimits) -> io::Result<PassInfo> {
    Ok(Source::open(file.as_ref(), limits, true)?.info)
}

/// Salvage the newest verified prefix from an abandoned .partial file
/// to a fresh BWF retaining the pass table. The output name must not end
/// in .partial. Never edits the original.
pub fn recover_passes(
    partial: impl AsRef<Path>,
    out_file: impl AsRef<Path>,
    limits: PassLimits,
) -> io::Result<PassInfo> {
    let dest = std::path::absolute(out_file)?;
    if pending_name(&dest) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Reserved .partial suffix on output",
        ));
    }
    disk::fresh_parent(&dest)?;
    let mut src = Source::open(partial.as_ref(), limits, false)?;
    let frames = src.info.passes.frames();
    let size = bwf::header_size(src.plan) as u64 + frames * u64::from(src.info.channels) * 4;
    check_output(size, limits)?;
    let mut stage = disk::copy_prefix(&mut src.file, &dest, src.plan, frames, src.hash)?;
    let (plan, n, hash) = journal::read(stage.as_file_mut(), true)?;
    if plan.table(n) != src.info.passes
        || plan.config.rate != src.info.rate
        || plan.config.channels != src.info.channels
        || hash != src.hash
    {
        return Err(ErrorKind::InvalidData.into());
    }
    src.unchanged()?;
    stage.persist_noclobber(dest).map_err(|e| e.error)?;
    Ok(src.info)
}

/// Write one standard Float32 BWF per pass with the folded playlist
/// position, keeping all channels in physical order. The new directory
/// appears as a unit only after verifying every output, including samples.
pub fn split_passes(
    file: impl AsRef<Path>,
    out_dir: impl AsRef<Path>,
    limits: PassLimits,
) -> io::Result<PassInfo> {
    if !cfg!(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )) {
        return Err(ErrorKind::Unsupported.into());
    }
    split_with(file.as_ref(), out_dir.as_ref(), limits, publish)
}

fn split_with(
    file: &Path,
    out_dir: &Path,
    limits: PassLimits,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<PassInfo> {
    let dest = std::path::absolute(out_dir)?;
    let parent = disk::fresh_parent(&dest)?;
    let mut src = Source::open(file, limits, true)?;
    check_output(src.info.split_bytes()?, limits)?;
    let mut stage = tempfile::Builder::new()
        .prefix(".radour-passes-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    export(&mut src, stage.path())?;
    File::open(stage.path())?.sync_all()?;
    src.unchanged()?;
    rename(stage.path(), &dest)?;
    stage.disable_cleanup(true);
    Ok(src.info)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub(super) fn publish(stage: &Path, dest: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    // A competing directory, even an empty one, must survive the race.
    renameat_with(CWD, stage, CWD, dest, RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
pub(super) fn publish(_stage: &Path, _dest: &Path) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

fn export(src: &mut Source, stage: &Path) -> io::Result<()> {
    let layout = WaveLayout::inspect(&mut src.file)?;
    let channels = usize::from(src.info.channels);
    let block = 16384 / channels;
    let mut pcm = vec![0.; block * channels];
    let mut scratch = vec![0; pcm.len() * 4];
    for pass in src.info.passes.iter() {
        let spec = src.info.spec(&pass);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(stage.join(pass.file_name()))?;
        let mut writer = WaveWriter::new(&mut output, spec)?;
        for at in pass.source.clone().step_by(block) {
            let count = (pass.source.end - at).min(block as u64) as usize * channels;
            let part = &mut pcm[..count];
            layout.read_interleaved(&mut src.file, at, part, &mut scratch)?;
            writer.write_interleaved(part)?;
        }
        writer.finish()?;
        output.sync_all()?;
    }
    verify(src, stage)
}

fn verify(src: &Source, stage: &Path) -> io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut digest = blake3::Hasher::new();
    for pass in src.info.passes.iter() {
        let spec = src.info.spec(&pass);
        let mut output = disk::open_source(&stage.join(pass.file_name()))?;
        let exported = WaveLayout::inspect(&mut output)?;
        if output.metadata()?.len() != spec.file_bytes()?
            || exported.frames() != spec.frames
            || exported.rate() != spec.rate
            || exported.channels() != spec.channels
            || exported.encoding() != spec.encoding
            || exported.time_reference(&mut output)? != spec.time_reference
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Pass header verification failed",
            ));
        }
        // Hash the *read-back* interleaved Float32 LE bytes, in pass order.
        // This also checks the split boundaries against the original digest.
        // WaveWriter places Float32 data last, with no trailing padding.
        let payload = spec.frames * u64::from(spec.channels) * 4;
        output.seek(SeekFrom::Start(spec.file_bytes()? - payload))?;
        let mut bytes = output.take(payload);
        digest.update_reader(&mut bytes)?;
        if bytes.limit() != 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    }
    if digest.finalize() != src.hash {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Pass PCM verification failed",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::takes::{Config, Punch, start_punched};
    use std::fs;

    const CONFIG: Config = Config {
        rate: 48000,
        channels: 1,
        start: 17,
        end: None,
        max_block: 11,
        queue_frames: 11,
    };

    fn period(width: i64) -> Punch {
        Punch {
            start: 17,
            end: Some(17 + width),
            repeat_every: Some(width),
        }
    }

    fn record(root: &Path) -> PathBuf {
        let path = root.join("original.wav");
        let (recorder, mut input) = start_punched(&path, CONFIG, period(4)).unwrap();
        input.push_interleaved(17, &[0.5; 11]).unwrap();
        assert_eq!(recorder.finish().unwrap().passes.len(), 3);
        path
    }

    #[test]
    fn refused_atomic_rename_cleans_all_stages_without_a_fallback() {
        let root = tempfile::tempdir().unwrap();
        let file = record(root.path());
        let original = fs::read(&file).unwrap();
        let dest = root.path().join("split");
        let error = split_with(&file, &dest, PassLimits::default(), |stage, dest| {
            assert_eq!(stage.read_dir()?.count(), 3);
            assert!(!dest.exists());
            Err(ErrorKind::Unsupported.into())
        })
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(&file).unwrap(), original);
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    #[test]
    fn even_an_empty_directory_created_after_validation_wins_the_race() {
        let root = tempfile::tempdir().unwrap();
        let file = record(root.path());
        let dest = root.path().join("split");
        let error = split_with(&file, &dest, PassLimits::default(), |stage, dest| {
            fs::create_dir(dest)?;
            publish(stage, dest)
        })
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(dest.read_dir().unwrap().count(), 0);
        assert_eq!(root.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn detect_replaced_input_and_read_back_both_timing_and_samples() {
        let root = tempfile::tempdir().unwrap();
        let file = record(root.path());
        let mut src = Source::open(&file, PassLimits::default(), true).unwrap();
        let stage = tempfile::tempdir_in(root.path()).unwrap();
        export(&mut src, stage.path()).unwrap();
        let last = stage.path().join("pass-0003.wav");
        let original = fs::read(&last).unwrap();
        let bext = original.windows(4).position(|k| k == b"bext").unwrap();
        for index in [bext + 346, original.len() - 1] {
            let mut corrupted = original.clone();
            corrupted[index] ^= 1;
            fs::write(&last, corrupted).unwrap();
            assert_eq!(
                verify(&src, stage.path()).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
        let other = root.path().join("other.wav");
        fs::copy(&file, &other).unwrap();
        fs::rename(other, file).unwrap();
        assert_eq!(src.unchanged().unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn estimate_rf64_plus_short_tail_and_reject_aggregate_overflow() {
        let width = 1 << 30;
        let info = |width, frames| PassInfo {
            rate: CONFIG.rate,
            channels: CONFIG.channels,
            passes: Plan::new(CONFIG, Some(period(width)))
                .unwrap()
                .table(frames),
        };
        let frames = width as u64 + 5;
        let bytes = info(width, frames).split_bytes().unwrap();
        assert_eq!(bytes, frames * 4 + 668 * 2 + 36);
        let too_many = info(1, i64::MAX as u64 - 17);
        assert_eq!(
            too_many.split_bytes().unwrap_err().kind(),
            ErrorKind::FileTooLarge
        );
    }
}
