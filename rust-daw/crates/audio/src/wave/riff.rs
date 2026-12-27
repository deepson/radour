// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Encoding, Endian, Format, MAX_CHUNKS, WaveLayout, chunk_end, chunk_start, invalid, read,
};
use std::io::{self, Read, Seek, SeekFrom};

fn word(input: &mut impl Read) -> io::Result<u16> {
    Ok(u16::from_le_bytes(read(input)?))
}
fn dword(input: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read(input)?))
}
fn size(input: &mut impl Read) -> io::Result<u64> {
    Ok(u64::from_le_bytes(read(input)?))
}

// A bext can follow the audio. Record only the location while walking the
// existing chunk table. A normal playback inspection never reads its body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Bext {
    Absent,
    Invalid,
    Chunk { header: u64, bytes: u32 },
}

impl Bext {
    pub(super) fn time_reference(self, input: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
        let malformed = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Ambiguous or malformed BWF bext",
            )
        };
        let (header, bytes) = match self {
            Self::Absent => return Ok(None),
            Self::Invalid => return Err(malformed()),
            Self::Chunk { header, bytes } => (header, bytes),
        };
        input.seek(SeekFrom::Start(header))?;
        if read::<4>(input)? != *b"bext" || dword(input)? != bytes {
            return Err(malformed());
        }
        // The fixed prefix includes UMID/loudness or reserved bytes. The
        // variable-length coding history after it is irrelevant to timing.
        let body = read::<602>(input)?;
        if u16::from_le_bytes([body[346], body[347]]) > 2 {
            return Err(malformed());
        }
        Ok(Some(u64::from_le_bytes(body[338..346].try_into().unwrap())))
    }
}

fn format(input: &mut impl Read, len: u64, wave64: bool) -> io::Result<Format> {
    if !(matches!(len, 16 | 18 | 40) || wave64 && len == 24) {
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
        // Some Wave64 writers include the alignment in the chunk length.
        (_, 24) if read::<8>(input)? == [0; 8] => {}
        _ => return Err(invalid()),
    }
    let encoding = match (tag, bits) {
        (1, 8) if wave64 => Encoding::U8,
        (1, 16 | 24 | 32) => Encoding::signed(u32::from(bits))?,
        (3, _) => Encoding::float(u32::from(bits))?,
        _ => return Err(invalid()),
    };
    let fmt = Format::new(rate, u32::from(channels), encoding, Endian::Little)?;
    if usize::from(align) != fmt.stride() || bytes_per_second != u32::from(align) * rate {
        return Err(invalid());
    }
    Ok(fmt)
}

pub(super) fn inspect(
    input: &mut (impl Read + Seek),
    end: u64,
    rf64: bool,
) -> io::Result<WaveLayout> {
    let riff = chunks(input, end, rf64, |input, len| format(input, len, false))?;
    let mut layout = riff.fmt.layout(riff.offset, riff.bytes, riff.count)?;
    layout.bext = riff.bext;
    Ok(layout)
}

// The catalog also supports formats outside WaveLayout (8-bit WAV, low
// sample rates). Its demuxer rounds an incomplete last frame down. Check the
// physical block alignment before accepting the decoded frame count.
#[cfg(unix)]
pub(crate) fn catalog_wave_frames(input: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
    let end = input.seek(SeekFrom::End(0))?;
    input.seek(SeekFrom::Start(4))?;
    let riff = chunks(input, end, false, |input, len| {
        if len < 16 {
            return Err(invalid());
        }
        let tag = word(input)?;
        if !matches!(tag, 1 | 3 | 0xfffe) {
            return Ok(None);
        }
        let channels = u32::from(word(input)?);
        read::<8>(input)?;
        let align = u32::from(word(input)?);
        let bits = u32::from(word(input)?);
        if align == 0 || !bits.is_multiple_of(8) || align != channels * (bits / 8) {
            return Err(invalid());
        }
        Ok(Some(u64::from(align)))
    })?;
    match riff.fmt {
        Some(align) if riff.bytes.is_multiple_of(align) => Ok(Some(riff.bytes / align)),
        Some(_) => Err(invalid()),
        None => Ok(None),
    }
}

struct Chunks<F> {
    fmt: F,
    offset: u64,
    bytes: u64,
    count: Option<u64>,
    bext: Bext,
}

fn chunks<R: Read + Seek, F>(
    input: &mut R,
    end: u64,
    rf64: bool,
    parse_fmt: impl Fn(&mut R, u64) -> io::Result<F>,
) -> io::Result<Chunks<F>> {
    let len = dword(input)?;
    if read::<4>(input)? != *b"WAVE" {
        return Err(invalid());
    }
    let (mut cursor, rf) = match rf64 {
        false if u64::from(len) + 8 == end => (12, None),
        true if len == u32::MAX => {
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
    let mut bext = Bext::Absent;
    for _ in 0..MAX_CHUNKS {
        if cursor == end {
            break;
        }
        let start = chunk_start(input, cursor, 8, end)?;
        let key = read::<4>(input)?;
        let raw = dword(input)?;
        let bytes = match (&key, rf, raw) {
            (b"data", Some((payload, _)), u32::MAX) => payload,
            (b"data", Some(_), _) | (_, _, u32::MAX) => return Err(invalid()),
            _ => u64::from(raw),
        };
        // Hound can end an odd-sized mono PCM payload exactly at the RIFF
        // boundary, without a final pad. Require both declared lengths to
        // match EOF. Intermediate chunks always need their alignment.
        cursor = if !rf64 && key == *b"data" && bytes == end - start {
            end
        } else {
            chunk_end(start, bytes, 2, end)?
        };
        match &key {
            b"bext" => {
                bext = match bext {
                    Bext::Absent if bytes >= 602 => Bext::Chunk {
                        header: start - 8,
                        bytes: raw,
                    },
                    _ => Bext::Invalid,
                }
            }
            b"fmt " if fmt.is_none() => fmt = Some(parse_fmt(input, bytes)?),
            b"data" if data.is_none() && fmt.is_some() => data = Some((start, bytes)),
            b"fmt " | b"data" | b"ds64" | b"wavl" => return Err(invalid()),
            b"LIST" if bytes >= 4 && read::<4>(input)? == *b"wavl" => return Err(invalid()),
            _ => {}
        }
    }
    if cursor != end {
        return Err(invalid());
    }
    let (offset, bytes) = data.ok_or_else(invalid)?;
    let count = rf.map(|(_, samples)| samples).filter(|&n| n != 0);
    Ok(Chunks {
        fmt: fmt.ok_or_else(invalid)?,
        offset,
        bytes,
        count,
        bext,
    })
}

pub(super) const RIFF_GUID: [u8; 12] = [
    0x2e, 0x91, 0xcf, 0x11, 0xa5, 0xd6, 0x28, 0xdb, 4, 0xc1, 0, 0,
];
pub(super) const WAVE_GUID: [u8; 12] = [
    0xf3, 0xac, 0xd3, 0x11, 0x8c, 0xd1, 0, 0xc0, 0x4f, 0x8e, 0xdb, 0x8a,
];

pub(super) fn wave64(input: &mut (impl Read + Seek), end: u64) -> io::Result<WaveLayout> {
    if read::<12>(input)? != RIFF_GUID
        || size(input)? != end
        || read::<4>(input)? != *b"wave"
        || read::<12>(input)? != WAVE_GUID
    {
        return Err(invalid());
    }
    let mut cursor = 40;
    let mut fmt = None;
    let mut data = None;
    let mut count = None;
    for _ in 0..MAX_CHUNKS {
        if cursor == end {
            break;
        }
        let start = chunk_start(input, cursor, 24, end)?;
        let key = read::<4>(input)?;
        let guid = read::<12>(input)?;
        // Wave64 counts the GUID and size field in each chunk. Headers
        // are 8-byte aligned. The last payload may end exactly at EOF.
        let bytes = size(input)?.checked_sub(24).ok_or_else(invalid)?;
        cursor = if bytes == end - start {
            end
        } else {
            chunk_end(start, bytes, 8, end)?
        };
        match &key {
            b"fmt " if guid == WAVE_GUID && fmt.is_none() => {
                fmt = Some(format(input, bytes, true)?)
            }
            b"data" if guid == WAVE_GUID && data.is_none() && fmt.is_some() => {
                data = Some((start, bytes))
            }
            b"fact" if guid == WAVE_GUID && bytes == 8 && count.is_none() => {
                count = Some(size(input)?)
            }
            b"fmt " | b"data" | b"fact" | b"wavl" => return Err(invalid()),
            _ => {}
        }
    }
    if cursor != end {
        return Err(invalid());
    }
    let (offset, bytes) = data.ok_or_else(invalid)?;
    fmt.ok_or_else(invalid)?.layout(offset, bytes, count)
}
