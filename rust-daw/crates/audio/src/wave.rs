// SPDX-License-Identifier: GPL-3.0-or-later
//! Random-access audio input for waveform jobs and offline plans.
//! This is disk I/O. Use a worker, never the audio callback. Keep the same
//! open handle for inspection and reads. No conversion of the sample rate,
//! clipping, source gain, summing or channel reordering happens here.
//!
//! `WaveLayout` accepts a single contiguous span of interleaved PCM. On Unix
//! use `flac::FlacReader` for native FLAC on an already-open file.
use std::io::{self, Read, Seek, SeekFrom};

mod aiff;
mod caf;
#[cfg(target_os = "linux")]
pub mod delivery;
#[cfg(unix)]
pub mod flac;
#[cfg(target_os = "linux")]
mod mp3;
pub mod resample;
mod riff;
#[cfg(unix)]
pub(crate) use riff::catalog_wave_frames;
#[cfg(target_os = "linux")]
pub mod streams;
pub mod writer;

const MAX_CHUNKS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    I16,
    I24,
    I32,
    F32,
    I8,
    U8,
    F64,
}
impl Encoding {
    fn width(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn signed(bits: u32) -> io::Result<Self> {
        match bits {
            8 => Ok(Self::I8),
            16 => Ok(Self::I16),
            24 => Ok(Self::I24),
            32 => Ok(Self::I32),
            _ => Err(invalid()),
        }
    }

    fn float(bits: u32) -> io::Result<Self> {
        match bits {
            32 => Ok(Self::F32),
            64 => Ok(Self::F64),
            _ => Err(invalid()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Endian {
    Little,
    Big,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Format {
    rate: u32,
    channels: u16,
    encoding: Encoding,
    endian: Endian,
}

impl Format {
    fn new(rate: u32, channels: u32, encoding: Encoding, endian: Endian) -> io::Result<Self> {
        if !(1..=64).contains(&channels) || !(8000..=384000).contains(&rate) {
            return Err(invalid());
        }
        Ok(Self {
            rate,
            channels: channels as u16,
            encoding,
            endian,
        })
    }

    fn stride(self) -> usize {
        usize::from(self.channels) * self.encoding.width()
    }

    fn layout(self, offset: u64, bytes: u64, count: Option<u64>) -> io::Result<WaveLayout> {
        let stride = self.stride() as u64;
        let frames = bytes / stride;
        if frames == 0 || !bytes.is_multiple_of(stride) || count.is_some_and(|n| n != frames) {
            return Err(invalid());
        }
        Ok(WaveLayout {
            offset,
            frames,
            format: self,
            bext: riff::Bext::Absent,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WaveLayout {
    offset: u64,
    frames: u64,
    format: Format,
    bext: riff::Bext,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsupported or incomplete PCM file",
    )
}

fn read<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

// Each parser checks both bounds before interpreting a chunk's payload.
// Seek across metadata, even if it is many GiB, without allocating for it.
fn chunk_start(input: &mut impl Seek, cursor: u64, header: u64, end: u64) -> io::Result<u64> {
    let start = cursor
        .checked_add(header)
        .filter(|&x| x <= end)
        .ok_or_else(invalid)?;
    input.seek(SeekFrom::Start(cursor))?;
    Ok(start)
}

fn chunk_end(start: u64, bytes: u64, alignment: u64, end: u64) -> io::Result<u64> {
    start
        .checked_add(bytes)
        .and_then(|next| next.checked_next_multiple_of(alignment))
        .filter(|&next| next <= end)
        .ok_or_else(invalid)
}

impl WaveLayout {
    /// Inspect RIFF/BWF, RF64 without an overflow table, Wave64, AIFF,
    /// uncompressed AIFC or CAF LPCM. Rates must be integral Hz.
    pub fn inspect(input: &mut (impl Read + Seek)) -> io::Result<Self> {
        let end = input.seek(SeekFrom::End(0))?;
        input.rewind()?;
        match &read::<4>(input)? {
            container @ (b"RIFF" | b"RF64") => riff::inspect(input, end, container == b"RF64"),
            b"riff" => riff::wave64(input, end),
            b"FORM" => aiff::inspect(input, end),
            b"caff" => caf::inspect(input, end),
            _ => Err(invalid()),
        }
    }

    /// Read BWF v0, v1 or v2 TimeReference in **source frames** from the
    /// same open, unchanged RIFF/RF64 file used for inspection. No bext
    /// returns None. A timestamp of zero is Some(0). Ambiguous or malformed
    /// metadata is an error here, without preventing ordinary sample reads.
    /// This operation may seek. Use resample::time_reference to map rates.
    pub fn time_reference(self, input: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
        self.bext.time_reference(input)
    }

    pub fn rate(self) -> u32 {
        self.format.rate
    }
    pub fn channels(self) -> u16 {
        self.format.channels
    }
    pub fn frames(self) -> u64 {
        self.frames
    }
    pub fn encoding(self) -> Encoding {
        self.format.encoding
    }
    pub fn scratch_bytes(self, frames: usize) -> Option<usize> {
        frames.checked_mul(self.format.stride())
    }

    /// Read exactly [at, at + out.len()). A seek failure, a short read,
    /// insufficient scratch or an invalid channel leaves all of out intact.
    pub fn read_channel(
        self,
        input: &mut (impl Read + Seek),
        channel: u16,
        at: u64,
        out: &mut [f32],
        scratch: &mut [u8],
    ) -> io::Result<()> {
        if channel >= self.channels() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bytes = self.read_span(input, at, out.len(), scratch)?;
        let first = usize::from(channel) * self.encoding().width();
        let rows = bytes
            .chunks_exact(self.format.stride())
            .map(|row| &row[first..]);
        self.decode_rows(rows, out);
        Ok(())
    }

    /// Read all channels in physical frame order in a single pass. `at` is a
    /// frame number. Pass one complete frame per group of channels() samples,
    /// and scratch_bytes(frame_count) bytes of reusable storage. On an error
    /// the output remains unchanged, just as for read_channel.
    pub fn read_interleaved(
        self,
        input: &mut (impl Read + Seek),
        at: u64,
        out: &mut [f32],
        scratch: &mut [u8],
    ) -> io::Result<()> {
        let channels = usize::from(self.channels());
        if !out.len().is_multiple_of(channels) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bytes = self.read_span(input, at, out.len() / channels, scratch)?;
        self.decode_rows(bytes.chunks_exact(self.encoding().width()), out);
        Ok(())
    }

    fn read_span<'a>(
        self,
        input: &mut (impl Read + Seek),
        at: u64,
        frames: usize,
        scratch: &'a mut [u8],
    ) -> io::Result<&'a [u8]> {
        if at > self.frames || frames as u64 > self.frames - at {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if frames == 0 {
            return Ok(&[]);
        }
        let bytes = self
            .scratch_bytes(frames)
            .and_then(|n| scratch.get_mut(..n))
            .ok_or(io::ErrorKind::InvalidInput)?;
        // inspect bounded the entire payload by the actual file length.
        input.seek(SeekFrom::Start(
            self.offset + at * self.format.stride() as u64,
        ))?;
        input.read_exact(bytes)?;
        Ok(bytes)
    }

    fn decode_rows<'a>(self, rows: impl Iterator<Item = &'a [u8]>, out: &mut [f32]) {
        match (self.encoding(), self.format.endian) {
            (Encoding::I8, _) => decode(rows, out, |[x]| f32::from(x as i8) / 128.),
            (Encoding::U8, _) => decode(rows, out, |[x]| (f32::from(x) - 128.) / 128.),
            (Encoding::I16, Endian::Little) => {
                decode(rows, out, |x| f32::from(i16::from_le_bytes(x)) / 32768.)
            }
            (Encoding::I16, Endian::Big) => {
                decode(rows, out, |x| f32::from(i16::from_be_bytes(x)) / 32768.)
            }
            // Left-align in i32 to keep the sign bit and all 24 significant bits.
            (Encoding::I24, Endian::Little) => decode(rows, out, |[a, b, c]| {
                i32::from_le_bytes([0, a, b, c]) as f32 / 2147483648.
            }),
            (Encoding::I24, Endian::Big) => decode(rows, out, |[a, b, c]| {
                i32::from_be_bytes([a, b, c, 0]) as f32 / 2147483648.
            }),
            (Encoding::I32, Endian::Little) => {
                decode(rows, out, |x| i32::from_le_bytes(x) as f32 / 2147483648.)
            }
            (Encoding::I32, Endian::Big) => {
                decode(rows, out, |x| i32::from_be_bytes(x) as f32 / 2147483648.)
            }
            (Encoding::F32, Endian::Little) => decode(rows, out, f32::from_le_bytes),
            (Encoding::F32, Endian::Big) => decode(rows, out, f32::from_be_bytes),
            (Encoding::F64, Endian::Little) => decode(rows, out, |x| f64::from_le_bytes(x) as f32),
            (Encoding::F64, Endian::Big) => decode(rows, out, |x| f64::from_be_bytes(x) as f32),
        }
    }
}

fn decode<'a, const WIDTH: usize>(
    rows: impl Iterator<Item = &'a [u8]>,
    out: &mut [f32],
    sample: impl Fn([u8; WIDTH]) -> f32,
) {
    for (y, row) in out.iter_mut().zip(rows) {
        // A complete frame and a checked channel always contain WIDTH bytes.
        *y = sample(row[..WIDTH].try_into().unwrap());
    }
}
