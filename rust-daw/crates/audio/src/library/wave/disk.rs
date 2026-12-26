use super::{Header, MinMax, WaveCache, Waveform, check, invalid, scan};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use std::fs::File;
use std::io::{self, Error, ErrorKind, Read, Write};
use tempfile::NamedTempFile;

// v1: fixed LE header, 256-frame blocks of channel pairs, BLAKE3(header + pairs).
const MAGIC: &[u8; 8] = b"DLWAVE01";
const HEADER: usize = 56;
const OVERHEAD: u64 = HEADER as u64 + 32;
const SUFFIX: &str = ".dlwave";
const CHUNK: usize = 2048;

impl Header {
    fn encode(&self) -> [u8; HEADER] {
        let mut bytes = [0; HEADER];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8..40].copy_from_slice(self.id.as_bytes());
        bytes[40..48].copy_from_slice(&self.frames.to_le_bytes());
        bytes[48..52].copy_from_slice(&(self.channels as u32).to_le_bytes());
        bytes[52..].copy_from_slice(&self.rate.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8; HEADER], id: blake3::Hash) -> io::Result<Self> {
        if &bytes[..8] != MAGIC || &bytes[8..40] != id.as_bytes() {
            return Err(invalid("wrong waveform version or content ID"));
        }
        Ok(Self {
            id,
            frames: u64::from_le_bytes(bytes[40..48].try_into().unwrap()),
            channels: u32::from_le_bytes(bytes[48..52].try_into().unwrap()) as usize,
            rate: u32::from_le_bytes(bytes[52..].try_into().unwrap()),
        })
    }
}

fn name(id: blake3::Hash) -> String {
    format!("{}{SUFFIX}", id.to_hex())
}

fn quota() -> Error {
    Error::new(ErrorKind::StorageFull, "wave cache byte budget exceeded")
}

impl WaveCache {
    pub(super) fn check_size(&self, pairs: usize) -> io::Result<u64> {
        let bytes = OVERHEAD + pairs as u64 * 8;
        if bytes > self.budget {
            return Err(quota());
        }
        Ok(bytes)
    }

    pub(super) fn read(&self, id: blake3::Hash, cancel: &dyn Fn() -> bool) -> io::Result<Waveform> {
        let dir = scan::directory(&self.dir)?;
        let mode = statat(&dir, name(id), AtFlags::SYMLINK_NOFOLLOW)?.st_mode;
        if FileType::from_raw_mode(mode) != FileType::RegularFile {
            return Err(invalid("expected a regular waveform file"));
        }
        let flags =
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
        let mut file = File::from(openat(&dir, name(id), flags, Mode::empty())?);
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(invalid("expected a regular waveform file"));
        }
        let mut bytes = [0; HEADER];
        file.read_exact(&mut bytes)?;
        let header = Header::decode(&bytes, id)?;
        let pairs = header.pairs()?;
        if meta.len() != self.check_size(pairs)? {
            return Err(invalid("wrong waveform length"));
        }
        let mut hash = blake3::Hasher::new();
        hash.update(&bytes);
        let mut base = Vec::with_capacity(pairs);
        let mut buf = [0; CHUNK * 8];
        while base.len() < pairs {
            check(cancel)?;
            let chunk = &mut buf[..(pairs - base.len()).min(CHUNK) * 8];
            file.read_exact(chunk)?;
            hash.update(chunk);
            for pair in chunk.as_chunks::<8>().0 {
                let min = f32::from_le_bytes(pair[..4].try_into().unwrap());
                let max = f32::from_le_bytes(pair[4..].try_into().unwrap());
                if !min.is_finite() || !max.is_finite() || min > max {
                    return Err(invalid("invalid waveform extrema"));
                }
                base.push(MinMax { min, max });
            }
        }
        let mut expected = [0; 32];
        file.read_exact(&mut expected)?;
        if hash.finalize() != expected || file.read(&mut [0])? != 0 {
            return Err(invalid("invalid waveform checksum or trailing data"));
        }
        Waveform::from_base(header, base, cancel)
    }

    pub(super) fn publish(
        &self,
        wave: &Waveform,
        cancel: &dyn Fn() -> bool,
        verify: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        let dir = scan::directory(&self.dir)?;
        dir.try_lock()?;
        let base = &wave.levels[0];
        let mut remaining = self.budget - self.check_size(base.len())?;
        // Reserve space under the same advisory lock as publication. Never
        // remove an existing file to make space, even if it looks corrupt.
        for item in Dir::read_from(&dir)? {
            check(cancel)?;
            let item = item?;
            let filename = item.file_name();
            if filename.to_bytes().ends_with(SUFFIX.as_bytes()) {
                let stat = statat(&dir, filename, AtFlags::SYMLINK_NOFOLLOW)?;
                remaining = remaining
                    .checked_sub(stat.st_size as u64)
                    .ok_or_else(quota)?;
            }
        }

        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        let mut hash = blake3::Hasher::new();
        let header = wave.header.encode();
        hash.update(&header);
        tmp.write_all(&header)?;
        let mut buf = Vec::with_capacity(CHUNK * 8);
        for chunk in base.chunks(CHUNK) {
            check(cancel)?;
            buf.clear();
            for pair in chunk {
                buf.extend_from_slice(&pair.min.to_le_bytes());
                buf.extend_from_slice(&pair.max.to_le_bytes());
            }
            hash.update(&buf);
            tmp.write_all(&buf)?;
        }
        tmp.write_all(hash.finalize().as_bytes())?;
        tmp.as_file().sync_all()?;
        check(cancel)?;
        verify()?;
        tmp.persist_noclobber(self.dir.join(name(wave.header.id)))?;
        dir.sync_all()
    }
}
