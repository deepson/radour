// SPDX-License-Identifier: GPL-3.0-or-later
//! Random-access, single-channel input for waveform jobs and offline plans.
//! This is disk I/O. Use a worker, never the audio callback. Keep the same
//! open handle for inspection and reads. No conversion of the sample rate,
//! clipping, source gain, summing or channel reordering happens here.
//!
//! Only accept an unambiguous single data chunk. Unknown layouts (including
//! compressed WAV) are left to the caller's general-purpose decoder.
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    I16,
    I24,
    I32,
    F32,
}
impl Encoding {
    fn width(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::I32 | Self::F32 => 4,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WaveLayout {
    offset: u64,
    frames: u64,
    rate: u32,
    channels: u16,
    encoding: Encoding,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsupported or incomplete WAVE file",
    )
}
fn read<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}
fn word(input: &mut impl Read) -> io::Result<u16> {
    Ok(u16::from_le_bytes(read(input)?))
}
fn dword(input: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read(input)?))
}
fn size(input: &mut impl Read) -> io::Result<u64> {
    Ok(u64::from_le_bytes(read(input)?))
}

fn format(input: &mut impl Read, len: u64) -> io::Result<(u32, u16, Encoding)> {
    if !matches!(len, 16 | 18 | 40) {
        return Err(invalid());
    }
    let mut tag = word(input)?;
    let channels = word(input)?;
    let rate = dword(input)?;
    let bytes_per_second = dword(input)?;
    let align = word(input)?;
    let bits = word(input)?;
    match (tag, len) {
        (0xfffe, 40) => {
            if word(input)? != 22 || word(input)? != bits {
                return Err(invalid());
            }
            // WAVEFORMATEXTENSIBLE. The mask names speakers, it does not
            // change which channel the source's physical ordinal denotes.
            let mask = dword(input)?;
            if mask != 0 && mask.count_ones() != u32::from(channels) {
                return Err(invalid());
            }
            tag = word(input)?;
            if read::<14>(input)? != [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71] {
                return Err(invalid());
            }
        }
        (_, 16) => {}
        (_, 18) if word(input)? == 0 => {}
        _ => return Err(invalid()),
    }
    let encoding = match (tag, bits) {
        (1, 16) => Encoding::I16,
        (1, 24) => Encoding::I24,
        (1, 32) => Encoding::I32,
        (3, 32) => Encoding::F32,
        _ => return Err(invalid()),
    };
    if !(1..=64).contains(&channels)
        || !(8000..=384000).contains(&rate)
        || usize::from(align) != encoding.width() * usize::from(channels)
        || bytes_per_second != u32::from(align) * rate
    {
        return Err(invalid());
    }
    Ok((rate, channels, encoding))
}

impl WaveLayout {
    /// RIFF, BWF and RF64 with no 64-bit overflow table. Skip metadata
    /// without buffering it, including bext, iXML, peak and padding chunks.
    pub fn inspect(input: &mut (impl Read + Seek)) -> io::Result<Self> {
        let end = input.seek(SeekFrom::End(0))?;
        input.rewind()?;
        let container = read::<4>(input)?;
        let len = dword(input)?;
        if read::<4>(input)? != *b"WAVE" {
            return Err(invalid());
        }
        let (mut cursor, rf) = match &container {
            b"RIFF" if u64::from(len) + 8 == end => (12u64, None),
            b"RF64" if len == u32::MAX => {
                if read::<4>(input)? != *b"ds64"
                    || dword(input)? != 28
                    || size(input)?.checked_add(8) != Some(end)
                {
                    return Err(invalid());
                }
                let data = size(input)?;
                let samples = size(input)?;
                if dword(input)? != 0 {
                    return Err(invalid());
                }
                (48, Some((data, samples)))
            }
            _ => return Err(invalid()),
        };
        let mut fmt = None;
        let mut data = None;
        for _ in 0..4096 {
            if cursor == end {
                break;
            }
            let start = cursor
                .checked_add(8)
                .filter(|&x| x <= end)
                .ok_or_else(invalid)?;
            input.seek(SeekFrom::Start(cursor))?;
            let key = read::<4>(input)?;
            let raw = dword(input)?;
            let bytes = match (&key, rf, raw) {
                (b"data", Some((payload, _)), u32::MAX) => payload,
                (b"data", Some(_), _) | (_, _, u32::MAX) => return Err(invalid()),
                _ => u64::from(raw),
            };
            cursor = start
                .checked_add(bytes)
                .and_then(|x| x.checked_add(bytes & 1))
                .filter(|&x| x <= end)
                .ok_or_else(invalid)?;
            match &key {
                b"fmt " if fmt.is_none() => fmt = Some(format(input, bytes)?),
                b"data" if data.is_none() && fmt.is_some() => data = Some((start, bytes)),
                b"fmt " | b"data" | b"ds64" | b"wavl" => return Err(invalid()),
                b"LIST" if bytes >= 4 && read::<4>(input)? == *b"wavl" => return Err(invalid()),
                _ => {}
            }
        }
        let (rate, channels, encoding) = fmt.ok_or_else(invalid)?;
        let (offset, bytes) = data.ok_or_else(invalid)?;
        let stride = u64::from(channels) * encoding.width() as u64;
        let frames = bytes / stride;
        if cursor != end
            || frames == 0
            || bytes % stride != 0
            || rf.is_some_and(|(_, n)| n != 0 && n != frames)
        {
            return Err(invalid());
        }
        Ok(Self {
            offset,
            frames,
            rate,
            channels,
            encoding,
        })
    }

    pub fn rate(self) -> u32 {
        self.rate
    }
    pub fn channels(self) -> u16 {
        self.channels
    }
    pub fn frames(self) -> u64 {
        self.frames
    }
    pub fn encoding(self) -> Encoding {
        self.encoding
    }
    pub fn scratch_bytes(self, frames: usize) -> Option<usize> {
        frames.checked_mul(usize::from(self.channels) * self.encoding.width())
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
        if channel >= self.channels || at > self.frames || out.len() as u64 > self.frames - at {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if out.is_empty() {
            return Ok(());
        }
        let width = self.encoding.width();
        let stride = usize::from(self.channels) * width;
        let first = usize::from(channel) * width;
        let bytes = self
            .scratch_bytes(out.len())
            .and_then(|n| scratch.get_mut(..n))
            .ok_or(io::ErrorKind::InvalidInput)?;
        // inspect bounded the entire payload by the actual file length.
        input.seek(SeekFrom::Start(self.offset + at * stride as u64))?;
        input.read_exact(bytes)?;
        let samples = bytes
            .chunks_exact(stride)
            .map(|row| &row[first..first + width]);
        match self.encoding {
            Encoding::I16 => {
                for (y, x) in out.iter_mut().zip(samples) {
                    *y = f32::from(i16::from_le_bytes([x[0], x[1]])) * (1. / 32768.);
                }
            }
            Encoding::I24 => {
                for (y, x) in out.iter_mut().zip(samples) {
                    *y = i32::from_le_bytes([0, x[0], x[1], x[2]]) as f32 * (1. / 2147483648.);
                }
            }
            Encoding::I32 => {
                for (y, x) in out.iter_mut().zip(samples) {
                    *y = i32::from_le_bytes([x[0], x[1], x[2], x[3]]) as f32 * (1. / 2147483648.);
                }
            }
            Encoding::F32 => {
                for (y, x) in out.iter_mut().zip(samples) {
                    *y = f32::from_le_bytes([x[0], x[1], x[2], x[3]]);
                }
            }
        }
        Ok(())
    }
}
