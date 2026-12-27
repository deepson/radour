// SPDX-License-Identifier: GPL-3.0-or-later
//! Native FLAC on an already-open local file. This allocates, seeks and performs
//! disk I/O. Use a worker, never the audio callback.
use super::{Encoding, MAX_CHUNKS};
use crate::library::{Format, LibraryReader};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use symphonia::core::io::{MediaSource, MediaSourceStream};

/// Limit the temporary space needed for all-or-error reads.
pub const MAX_BLOCK_FRAMES: usize = 65_536;
const PREFIX: usize = 4 + 4 + 34;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

/// Present STREAMINFO and the original audio payload to the catalog decoder.
/// Skip ancillary blocks by offset, so pictures cannot exhaust memory and
/// untrusted seek table entries cannot redirect a read. No shared OS cursor.
#[derive(Clone)]
struct Source {
    file: Arc<File>,
    prefix: [u8; PREFIX],
    skipped: u64,
    len: u64,
    pos: u64,
}

impl Source {
    fn new(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut prefix = [0; PREFIX];
        file.read_exact_at(&mut prefix, 0)?;
        if &prefix[..4] != b"fLaC" || prefix[4] & 127 != 0 || prefix[5..8] != [0, 0, 34] {
            return Err(invalid("expected FLAC STREAMINFO"));
        }
        let mut audio = PREFIX as u64;
        let mut last = prefix[4] & 128 != 0;
        for _ in 1..MAX_CHUNKS {
            if last {
                break;
            }
            let mut block = [0; 4];
            file.read_exact_at(&mut block, audio)?;
            if matches!(block[0] & 127, 0 | 127) {
                return Err(invalid("invalid FLAC metadata block"));
            }
            last = block[0] & 128 != 0;
            block[0] = 0;
            audio += 4 + u64::from(u32::from_be_bytes(block));
        }
        if !last || audio >= metadata.len() {
            return Err(invalid("missing FLAC audio payload"));
        }
        // Do not let the probe scan an arbitrary gap for a later sync marker.
        let mut sync = [0; 2];
        file.read_exact_at(&mut sync, audio)?;
        if !matches!(sync, [0xff, 0xf8 | 0xf9]) {
            return Err(invalid("missing initial FLAC sync marker"));
        }
        prefix[4] = 128;
        let skipped = audio - PREFIX as u64;
        Ok(Self {
            file: Arc::new(file.try_clone()?),
            prefix,
            skipped,
            len: metadata.len() - skipped,
            pos: 0,
        })
    }

    fn reader(&self) -> io::Result<LibraryReader> {
        let stream = MediaSourceStream::new(Box::new(self.clone()), Default::default());
        LibraryReader::from_stream(stream, Format::Flac)
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = if self.pos < PREFIX as u64 {
            self.prefix[self.pos as usize..].as_ref().read(buf)?
        } else {
            let count = (self.len - self.pos).min(buf.len() as u64) as usize;
            self.file
                .read_at(&mut buf[..count], self.pos + self.skipped)?
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Source {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        }
        .ok_or(ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// Keep one decoded packet across adjacent and overlapping reads, independently
/// of the caller's block size. Positions and lengths are in source sample frames.
pub struct FlacReader {
    source: Source,
    reader: LibraryReader,
    encoding: Encoding,
    first: u64,
    next: u64,
    packet: Vec<f32>,
    scratch: Vec<f32>,
}

impl FlacReader {
    /// Require a known, non-zero STREAMINFO length. Check both ends, then
    /// validate packet continuity as ranges are decoded. The file must remain
    /// unchanged for the reader's lifetime. Its external position is untouched.
    pub fn open(file: &File) -> io::Result<Self> {
        let source = Source::new(file)?;
        let reader = source.reader()?;
        let info = reader.info();
        if !(8000..=384000).contains(&info.rate) || info.channels > 8 {
            return Err(invalid("unsupported FLAC format"));
        }
        let encoding = match info.bits {
            Some(16) => Encoding::I16,
            Some(24) => Encoding::I24,
            _ => return Err(invalid("expected 16 or 24 bit FLAC")),
        };
        let mut result = Self {
            source,
            reader,
            encoding,
            first: 0,
            next: 0,
            packet: Vec::new(),
            scratch: Vec::new(),
        };
        result.fetch(0)?;
        result.fetch(result.frames() - 1)?;
        Ok(result)
    }

    pub fn rate(&self) -> u32 {
        self.reader.info().rate
    }
    pub fn channels(&self) -> u16 {
        self.reader.info().channels as u16
    }
    pub fn frames(&self) -> u64 {
        self.reader.info().frames
    }
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }
    pub fn bits_per_sample(&self) -> u16 {
        (self.encoding.width() * 8) as u16
    }

    /// Fill one zero-based channel. On error the destination is unchanged.
    pub fn read_channel(&mut self, channel: u16, at: u64, out: &mut [f32]) -> io::Result<()> {
        if channel >= self.channels() {
            return Err(ErrorKind::InvalidInput.into());
        }
        self.read(at, out, Some(usize::from(channel)))
    }

    /// Fill whole interleaved frames. On error the destination is unchanged.
    pub fn read_interleaved(&mut self, at: u64, out: &mut [f32]) -> io::Result<()> {
        self.read(at, out, None)
    }

    fn read(&mut self, mut at: u64, out: &mut [f32], channel: Option<usize>) -> io::Result<()> {
        let channels = usize::from(self.channels());
        let stride = if channel.is_some() { 1 } else { channels };
        let frames = out.len() / stride;
        if !out.len().is_multiple_of(stride)
            || frames > MAX_BLOCK_FRAMES
            || at > self.frames()
            || frames as u64 > self.frames() - at
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        self.scratch.clear();
        let end = at + frames as u64;
        while at < end {
            self.fetch(at)?;
            let stop = end.min(self.next);
            let start = (at - self.first) as usize * channels;
            let limit = (stop - self.first) as usize * channels;
            let pcm = &self.packet[start..limit];
            if let Some(ch) = channel {
                self.scratch
                    .extend(pcm.chunks_exact(channels).map(|frame| frame[ch]));
            } else {
                self.scratch.extend_from_slice(pcm);
            }
            at = stop;
        }
        out.copy_from_slice(&self.scratch);
        Ok(())
    }

    fn fetch(&mut self, at: u64) -> io::Result<()> {
        if (self.first..self.next).contains(&at) {
            return Ok(());
        }
        let mut pos = self.next;
        // An interrupted packet cannot be reused. Force reposition on retry.
        self.first = u64::MAX;
        self.next = u64::MAX;
        if pos != at {
            pos = self.seek(at)?;
        }
        loop {
            let n = self.reader.packet(pos, &mut self.packet)?;
            if pos + n == self.frames() {
                self.reader.check_end()?;
            }
            if at < pos + n {
                self.first = pos;
                self.next = pos + n;
                return Ok(());
            }
            pos += n;
        }
    }

    fn seek(&mut self, at: u64) -> io::Result<u64> {
        // Start each discontinuous seek with a clean FLAC parser. In 0.6.1
        // landing exactly on a sync marker may leave the preceding packet's
        // sequence number in the parser, notably on backward seeks to zero.
        self.reader = self.source.reader()?;
        // A byte bisection can land inside a large final packet with no
        // following sync marker. Retry further back, then decode forward.
        let mut target = at;
        let mut back = u64::from(u16::from_be_bytes([
            self.source.prefix[10],
            self.source.prefix[11],
        ]))
        .max(1);
        while target > 0 {
            if let Ok(pos) = self.reader.seek(target) {
                return Ok(pos);
            }
            self.reader = self.source.reader()?;
            target = target.saturating_sub(back);
            back *= 2;
        }
        Ok(0)
    }
}
