// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Encoding, Endian, Format, MAX_CHUNKS, WaveLayout, chunk_end, chunk_start, invalid, read,
};
use std::io::{self, Read, Seek};

fn word(input: &mut impl Read) -> io::Result<u16> {
    Ok(u16::from_le_bytes(read(input)?))
}
fn dword(input: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(read(input)?))
}
fn size(input: &mut impl Read) -> io::Result<u64> {
    Ok(u64::from_le_bytes(read(input)?))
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
        cursor = chunk_end(start, bytes, 2, end)?;
        match &key {
            b"fmt " if fmt.is_none() => fmt = Some(format(input, bytes, false)?),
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
    fmt.ok_or_else(invalid)?.layout(offset, bytes, count)
}

const RIFF_GUID: [u8; 12] = [
    0x2e, 0x91, 0xcf, 0x11, 0xa5, 0xd6, 0x28, 0xdb, 4, 0xc1, 0, 0,
];
const WAVE_GUID: [u8; 12] = [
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
