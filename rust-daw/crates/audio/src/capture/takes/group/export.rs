// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline group publication. At most eight sinks at once. No user-provided
//! ID or source path is ever interpreted as an output file name.
use super::{ArmSet, Captured, Restored, Track};
use crate::{
    capture::takes::{PassLimits, disk, split},
    wave::{
        Encoding, WaveLayout,
        writer::{Spec, WaveWriter},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, Permissions},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

const BATCH: usize = 8;
pub(super) const MANIFEST: &str = "manifest.json";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackFile {
    pub id: String,
    pub name: String,
    /// Digest of the whole BWF, including its timing metadata.
    pub blake3: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u8,
    pub inputs: u16,
    pub tracks: Vec<Track>,
    pub rate: u32,
    pub start: i64,
    pub frames: u64,
    pub files: Vec<TrackFile>,
    /// Always present after explicit restart recovery, including a complete
    /// take originally retained because publication failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<Restored>,
    /// Canonical manifest digest, computed with this field set to "".
    pub blake3: String,
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "Invalid or changed recording group")
}

pub(super) fn file_name(index: usize) -> String {
    format!("track-{:04}.wav", index + 1)
}

pub(super) fn create(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

pub(super) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let mut file = create(path)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.sync_all()
}

impl Manifest {
    pub(super) fn empty(arm: &ArmSet, rate: u32, start: i64, frames: u64) -> Self {
        Self {
            version: 1,
            inputs: arm.inputs(),
            tracks: arm.tracks().to_vec(),
            rate,
            start,
            frames,
            files: Vec::new(),
            restored: None,
            blake3: String::new(),
        }
    }

    pub(super) fn bytes(&self, arm: &ArmSet) -> io::Result<u64> {
        arm.selected().try_fold(0u64, |total, (_, track)| {
            let bytes = self.spec(track.inputs.len()).file_bytes()?;
            total
                .checked_add(bytes)
                .ok_or_else(|| ErrorKind::FileTooLarge.into())
        })
    }

    /// Restore the stopped selection, including unarmed and safe tracks.
    pub fn arming(&self) -> io::Result<ArmSet> {
        ArmSet::new(self.inputs, self.tracks.clone())
    }

    fn digest(&self) -> io::Result<String> {
        Ok(blake3::hash(&serde_json::to_vec(self)?)
            .to_hex()
            .to_string())
    }

    fn spec(&self, channels: usize) -> Spec {
        Spec {
            rate: self.rate,
            channels: channels as u16,
            frames: self.frames,
            encoding: Encoding::F32,
            time_reference: Some(self.start as u64),
            tpdf_seed: None,
        }
    }

    /// Check the exact file set, stable IDs, channel counts, lengths,
    /// BWF positions and whole-file digests before using a batch.
    pub fn read(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::read_limited(path.as_ref(), u64::MAX)
    }

    pub(super) fn read_limited(path: &Path, max_bytes: u64) -> io::Result<Self> {
        if !path.symlink_metadata()?.is_dir() {
            return Err(invalid());
        }
        let file = disk::open_source(&path.join(MANIFEST))?;
        let mut bytes = Vec::new();
        const LIMIT: u64 = 256 * 1024;
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(ErrorKind::FileTooLarge.into());
        }
        let mut manifest: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let expected = std::mem::take(&mut manifest.blake3);
        if expected != manifest.digest()? {
            return Err(invalid());
        }
        manifest.blake3 = expected;
        let arm = manifest.arming()?;
        if manifest.version != 1
            || manifest.start < 0
            || manifest.frames == 0
            || manifest.files.is_empty()
            || manifest.files.len() != arm.selected().count()
        {
            return Err(invalid());
        }
        if manifest.bytes(&arm)? > max_bytes {
            return Err(ErrorKind::FileTooLarge.into());
        }
        if let Some(recovery) = &manifest.restored {
            recovery.validate(manifest.start, manifest.frames)?;
        }
        let mut entries = path.read_dir()?;
        for _ in 0..=manifest.files.len() {
            entries.next().ok_or_else(invalid)??;
        }
        if entries.next().is_some() {
            return Err(invalid());
        }
        for ((i, track), entry) in arm.selected().zip(&manifest.files) {
            if entry.id != track.id || entry.name != file_name(i) {
                return Err(invalid());
            }
            let spec = manifest.spec(track.inputs.len());
            let mut wav = disk::open_source(&path.join(&entry.name))?;
            let layout = WaveLayout::inspect(&mut wav)?;
            if wav.metadata()?.len() != spec.file_bytes()?
                || layout.encoding() != Encoding::F32
                || layout.rate() != spec.rate
                || layout.channels() != spec.channels
                || layout.frames() != spec.frames
                || layout.time_reference(&mut wav)? != spec.time_reference
            {
                return Err(invalid());
            }
            wav.rewind()?;
            let mut digest = blake3::Hasher::new();
            digest.update_reader(wav)?;
            if digest.finalize().to_hex().as_str() != entry.blake3 {
                return Err(invalid());
            }
        }
        Ok(manifest)
    }
}

struct Sink {
    file: File,
    digest: blake3::Hasher,
}

impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let accepted = self.file.write(data)?;
        self.digest.update(&data[..accepted]);
        Ok(accepted)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct Lane<'a> {
    track: &'a Track,
    name: String,
    offset: usize,
}

pub(super) fn render(
    source: &mut split::Source,
    directory: &Path,
    arm: &ArmSet,
    result: &mut Manifest,
) -> io::Result<()> {
    // A pending file can have stale or torn RIFF lengths. Source::open
    // validated the rdtk receipt and the entire prefix before this point.
    let width = usize::from(source.info.channels);
    let at = source.payload_start();
    let mut lanes = Vec::new();
    let mut offset = 0;
    for (i, track) in arm.selected() {
        lanes.push(Lane {
            track,
            name: file_name(i),
            offset,
        });
        offset += track.inputs.len();
    }
    if offset != width {
        return Err(invalid());
    }
    let frames = 16384 / width;
    let mut scratch = vec![0; frames * width * 4];
    let mut selected = vec![0.; frames * width];
    for batch in lanes.chunks(BATCH) {
        let mut files = Vec::new();
        for lane in batch {
            files.push(Sink {
                file: create(&directory.join(&lane.name))?,
                digest: blake3::Hasher::new(),
            });
        }
        let mut writers = Vec::new();
        for (lane, sink) in batch.iter().zip(&mut files) {
            writers.push(WaveWriter::new(sink, result.spec(lane.track.inputs.len()))?);
        }
        source.file.seek(SeekFrom::Start(at))?;
        let mut payload = blake3::Hasher::new();
        for start in (0..result.frames).step_by(frames) {
            let n = (result.frames - start).min(frames as u64) as usize;
            let block = &mut scratch[..n * width * 4];
            source.file.read_exact(block)?;
            payload.update(block);
            for (lane, writer) in batch.iter().zip(&mut writers) {
                let channels = lane.track.inputs.len();
                let out = &mut selected[..n * channels];
                for (src, dst) in block
                    .chunks_exact(width * 4)
                    .zip(out.chunks_exact_mut(channels))
                {
                    for (word, sample) in src[lane.offset * 4..].as_chunks::<4>().0.iter().zip(dst)
                    {
                        *sample = f32::from_le_bytes(*word);
                    }
                }
                writer.write_interleaved(out)?;
            }
        }
        if payload.finalize() != source.hash {
            return Err(invalid());
        }
        for writer in writers {
            writer.finish()?;
        }
        for (lane, sink) in batch.iter().zip(files) {
            sink.file.sync_all()?;
            result.files.push(TrackFile {
                id: lane.track.id.clone(),
                name: lane.name.clone(),
                blake3: sink.digest.finalize().to_hex().to_string(),
            });
        }
    }
    Ok(())
}

pub(super) fn publish(
    input: &Path,
    captured: &Captured,
    destination: &Path,
) -> io::Result<Manifest> {
    publish_with(input, captured, destination, render, split::publish)
}

fn publish_with(
    input: &Path,
    captured: &Captured,
    destination: &Path,
    write: impl FnOnce(&mut split::Source, &Path, &ArmSet, &mut Manifest) -> io::Result<()>,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<Manifest> {
    let arm = &captured.arm;
    let rate = captured.rate;
    let window = &captured.window;
    let dest = std::path::absolute(destination)?;
    disk::fresh_parent(&dest)?;
    let limits = PassLimits {
        max_input_bytes: u64::MAX,
        max_passes: 1,
        ..PassLimits::default()
    };
    let mut source = split::Source::open(input, limits, true)?;
    let pass = source.info.passes.get(0).ok_or_else(invalid)?;
    if pass.partial
        || &pass.timeline != window
        || source.info.rate != rate
        || source.hash != captured.digest
    {
        return Err(invalid());
    }
    let manifest = Manifest::empty(arm, rate, window.start, source.info.passes.frames());
    stage_output(&mut source, arm, manifest, &dest, write, rename)
}

pub(super) fn stage_output(
    source: &mut split::Source,
    arm: &ArmSet,
    mut manifest: Manifest,
    dest: &Path,
    write: impl FnOnce(&mut split::Source, &Path, &ArmSet, &mut Manifest) -> io::Result<()>,
    rename: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<Manifest> {
    let parent = disk::fresh_parent(dest)?;
    let mut stage = tempfile::Builder::new()
        .prefix(".radour-tracks-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    write(source, stage.path(), arm, &mut manifest)?;
    manifest.blake3 = manifest.digest()?;
    write_json(&stage.path().join(MANIFEST), &manifest)?;
    if Manifest::read(stage.path())? != manifest {
        return Err(invalid());
    }
    File::open(stage.path())?.sync_all()?;
    source.unchanged()?;
    rename(stage.path(), dest)?;
    stage.disable_cleanup(true);
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::takes::{Config, Punch, start_punched};
    use std::fs;

    #[test]
    fn failed_second_batch_or_final_rename_cleans_the_entire_staging_directory() {
        let n = BATCH + 1;
        let tracks = (0..n)
            .map(|id| Track {
                id: id.to_string(),
                armed: true,
                record_safe: false,
                inputs: vec![0],
            })
            .collect();
        let arm = ArmSet::new(1, tracks).unwrap();
        let root = tempfile::tempdir().unwrap();
        let input = root.path().join("capture.wav");
        let dest = root.path().join("dest");
        let config = Config {
            rate: 48000,
            channels: n as u16,
            start: 5,
            end: Some(6),
            max_block: 1,
            queue_frames: 1,
        };
        let punch = Punch {
            start: 5,
            end: Some(6),
            repeat_every: None,
        };
        let (recorder, mut writer) = start_punched(&input, config, punch).unwrap();
        writer.push_interleaved(5, &[0.25; BATCH + 1]).unwrap();
        let (_, digest) = recorder.finish_with_digest().unwrap();
        let captured = Captured {
            arm,
            rate: 48000,
            window: 5..6,
            digest,
        };
        let before = fs::read(&input).unwrap();
        let result = publish_with(
            &input,
            &captured,
            &dest,
            |source, stage, arm, manifest| {
                create(&stage.join(file_name(BATCH)))?;
                let failure = render(source, stage, arm, manifest);
                assert_eq!(manifest.files.len(), BATCH);
                assert!(!dest.exists());
                failure
            },
            |_, _| unreachable!(),
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
        assert!(!dest.exists());
        let result = publish_with(&input, &captured, &dest, render, |stage, destination| {
            assert_eq!(Manifest::read(stage)?.files.len(), n);
            assert!(!destination.exists());
            Err(ErrorKind::Unsupported.into())
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Unsupported);
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
        assert!(!dest.exists());
        assert_eq!(fs::read(&input).unwrap(), before);
    }
}
