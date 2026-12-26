//! Content-addressed channel extrema, independent of the catalog and of playback gain.
//! Call from a worker. Cancellation callbacks return true to stop.
mod disk;
mod zoom;

use super::{Library, Metadata, audio::Reader, scan};
use std::io::{self, Error, ErrorKind};
use std::ops::Range;
use std::path::{Path, PathBuf};

pub const BLOCK_FRAMES: u64 = 256;
const FANOUT: usize = 8;
const MAX_PAIRS: u64 = 2 * 1024 * 1024;

fn check(cancel: &dyn Fn() -> bool) -> io::Result<()> {
    if cancel() {
        return Err(Error::new(ErrorKind::Interrupted, "waveform cancelled"));
    }
    Ok(())
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinMax {
    pub min: f32,
    pub max: f32,
}

impl MinMax {
    const EMPTY: Self = Self {
        min: f32::INFINITY,
        max: f32::NEG_INFINITY,
    };

    fn merge(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }
}

fn add_frame(peaks: &mut [MinMax], pcm: &[f32]) {
    for (p, &x) in peaks.iter_mut().zip(pcm) {
        p.merge(MinMax { min: x, max: x });
    }
}

#[derive(Debug, PartialEq)]
pub struct Column {
    /// Half-open source-frame interval. The last column can be short.
    pub range: Range<u64>,
    pub channels: Vec<MinMax>,
}

struct Header {
    id: blake3::Hash,
    frames: u64,
    channels: usize,
    rate: u32,
}

impl Header {
    fn pairs(&self) -> io::Result<usize> {
        if self.frames == 0
            || !(1..=32).contains(&self.channels)
            || !(1..=384000).contains(&self.rate)
        {
            return Err(invalid("invalid waveform dimensions"));
        }
        let blocks = self.frames.div_ceil(BLOCK_FRAMES);
        if blocks > MAX_PAIRS / self.channels as u64 {
            return Err(Error::new(
                ErrorKind::FileTooLarge,
                "waveform exceeds 16 MiB of peaks",
            ));
        }
        Ok(blocks as usize * self.channels)
    }

    fn verify(&self, info: &Metadata) -> io::Result<()> {
        if (self.frames, self.channels, self.rate) != (info.frames, info.channels, info.rate) {
            return Err(invalid("catalog and waveform disagree"));
        }
        Ok(())
    }
}

/// Immutable snapshot. Only the base level is stored on disk.
pub struct Waveform {
    header: Header,
    // At each level channels for one time interval are adjacent.
    levels: Vec<Vec<MinMax>>,
}

impl Waveform {
    pub fn frames(&self) -> u64 {
        self.header.frames
    }
    pub fn channels(&self) -> usize {
        self.header.channels
    }
    pub fn rate(&self) -> u32 {
        self.header.rate
    }
    pub fn id(&self) -> String {
        self.header.id.to_hex().to_string()
    }

    fn from_base(header: Header, base: Vec<MinMax>, cancel: &dyn Fn() -> bool) -> io::Result<Self> {
        let channels = header.channels;
        let mut levels = vec![base];
        // Derive complete parent blocks only. Never pad a short tail with zero.
        while let Some(prev) = levels.last() {
            if prev.len() < FANOUT * channels {
                break;
            }
            let mut next = Vec::with_capacity(prev.len() / FANOUT);
            for (i, group) in prev.chunks_exact(FANOUT * channels).enumerate() {
                if i % 256 == 0 {
                    check(cancel)?;
                }
                let offset = next.len();
                next.extend_from_slice(&group[..channels]);
                for block in group[channels..].chunks_exact(channels) {
                    for (dst, &src) in next[offset..].iter_mut().zip(block) {
                        dst.merge(src);
                    }
                }
            }
            levels.push(next);
        }
        check(cancel)?;
        Ok(Self { header, levels })
    }
}

/// Names are derived only from canonical BLAKE3 IDs. Provide a private, existing
/// absolute directory and a total byte budget. No automatic eviction.
pub struct WaveCache {
    dir: PathBuf,
    budget: u64,
}

impl WaveCache {
    pub fn new(dir: &Path, budget: u64) -> io::Result<Self> {
        scan::directory(dir)?;
        Ok(Self {
            dir: dir.to_owned(),
            budget,
        })
    }

    /// Explicit offline lookup. Requires neither Library nor the audio path.
    pub fn load(&self, id: &str, cancel: &dyn Fn() -> bool) -> io::Result<Waveform> {
        check(cancel)?;
        let key = blake3::Hash::from_hex(id).map_err(|_| invalid("invalid waveform ID"))?;
        if key.to_hex().as_str() != id {
            return Err(invalid("noncanonical waveform ID"));
        }
        self.read(key, cancel)
    }

    /// Validate the selected source by content even on a hit. Return true for a
    /// hit. To zoom repeatedly retain the returned snapshot instead of preparing again.
    pub fn prepare(
        &self,
        library: &Library,
        path: &Path,
        id: &str,
        cancel: &dyn Fn() -> bool,
    ) -> io::Result<(Waveform, bool)> {
        check(cancel)?;
        let (path, entry) = library.selected(path, id)?;
        let info = &entry.metadata;
        let header = Header {
            id: blake3::Hash::from_hex(id).map_err(|_| invalid("invalid waveform ID"))?,
            frames: info.frames,
            channels: info.channels,
            rate: info.rate,
        };
        let pairs = header.pairs()?;
        self.check_size(pairs)?;
        let mut file = scan::reopen(path, &entry.stamp)?;
        let key = scan::hash_file(&mut file, || check(cancel))?;
        if key != header.id {
            return Err(invalid("source content changed, rescan"));
        }
        match self.read(key, cancel) {
            Ok(wave) => {
                wave.header.verify(info)?;
                scan::reopen(path, &entry.stamp)?;
                return Ok((wave, true));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }

        check(cancel)?;
        let mut reader = Reader::checked(&file, info)?;
        let mut base = vec![MinMax::EMPTY; pairs];
        let mut pos = 0;
        reader.read(0, header.frames, |pcm| {
            check(cancel)?;
            for frame in pcm.chunks_exact(header.channels) {
                let offset = (pos / BLOCK_FRAMES) as usize * header.channels;
                add_frame(&mut base[offset..offset + header.channels], frame);
                pos += 1;
            }
            Ok(())
        })?;
        let wave = Waveform::from_base(header, base, cancel)?;
        entry.stamp.check(&file)?;
        self.publish(&wave, cancel, || scan::reopen(path, &entry.stamp).map(drop))?;
        Ok((wave, false))
    }
}
