// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Encoding, Endian, Format, MAX_CHUNKS, WaveLayout, chunk_end, chunk_start, invalid, read,
};
use std::io::{self, Read, Seek, SeekFrom};

// AIFF stores a positive 80-bit extended value with an explicit integer
// bit. Reject noncanonical or fractional rates, even below f64 precision.
fn rate(input: &mut impl Read) -> io::Result<u32> {
    let exponent = u16::from_be_bytes(read(input)?);
    let significand = u64::from_be_bytes(read(input)?);
    if !(16383 + 12..=16383 + 18).contains(&exponent) || significand >> 63 == 0 {
        return Err(invalid());
    }
    let shift = 16383 + 63 - exponent;
    let hz = significand >> shift;
    if hz << shift != significand {
        return Err(invalid());
    }
    Ok(hz as u32)
}

fn common(input: &mut impl Read, bytes: u64, aifc: bool) -> io::Result<(Format, u64)> {
    if (aifc && bytes < 23) || (!aifc && bytes != 18) {
        return Err(invalid());
    }
    let channels = u16::from_be_bytes(read(input)?);
    let frames = u32::from_be_bytes(read(input)?);
    let bits = u32::from(u16::from_be_bytes(read(input)?));
    let rate = rate(input)?;
    let compression = if aifc {
        let code = read::<4>(input)?;
        // Pascal compression name, possibly padded to an even length.
        let len = 23 + u64::from(read::<1>(input)?[0]);
        if bytes != len && bytes != len.next_multiple_of(2) {
            return Err(invalid());
        }
        code
    } else {
        *b"NONE"
    };
    let (encoding, endian) = match (&compression, bits) {
        (b"NONE" | b"twos", _) | (b"in24", 24) | (b"in32", 32) => {
            (Encoding::signed(bits)?, Endian::Big)
        }
        // libsndfile emits '42n1' (digit 1) and '23ni' for little-endian 24/32.
        (b"sowt", _) | (b"42n1", 24) | (b"23ni", 32) => (Encoding::signed(bits)?, Endian::Little),
        (b"raw ", 8) => (Encoding::U8, Endian::Big),
        (b"fl32" | b"FL32", 32) => (Encoding::F32, Endian::Big),
        (b"fl64" | b"FL64", 64) => (Encoding::F64, Endian::Big),
        _ => return Err(invalid()),
    };
    let format = Format::new(rate, u32::from(channels), encoding, endian)?;
    Ok((format, u64::from(frames)))
}

pub(super) fn inspect(input: &mut (impl Read + Seek), end: u64) -> io::Result<WaveLayout> {
    if u64::from(u32::from_be_bytes(read(input)?)) + 8 != end {
        return Err(invalid());
    }
    let aifc = match &read::<4>(input)? {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(invalid()),
    };
    let mut version = false;
    let mut fmt = None;
    let mut data = None;
    let mut cursor = 12;
    for _ in 0..MAX_CHUNKS {
        if cursor == end {
            break;
        }
        let start = chunk_start(input, cursor, 8, end)?;
        let key = read::<4>(input)?;
        let bytes = u64::from(u32::from_be_bytes(read(input)?));
        cursor = chunk_end(start, bytes, 2, end)?;
        match &key {
            b"FVER" if aifc && !version && bytes == 4 => {
                if u32::from_be_bytes(read(input)?) != 0xa280_5140 {
                    return Err(invalid());
                }
                version = true;
            }
            b"COMM" if fmt.is_none() => fmt = Some(common(input, bytes, aifc)?),
            b"SSND" if data.is_none() && bytes >= 8 => {
                let (format, frames) = fmt.ok_or_else(invalid)?;
                let skip = 8 + u64::from(u32::from_be_bytes(read(input)?));
                let block = u32::from_be_bytes(read(input)?);
                if block != 0 || skip > bytes {
                    return Err(invalid());
                }
                // Some writers include a single word-alignment byte in
                // SSND. Only allow a zero pad after the exact COMM count.
                let samples = frames * format.stride() as u64;
                let used = skip + samples;
                if used != bytes {
                    // A whole extra frame (mono 8-bit) is ambiguous.
                    if format.stride() == 1 || used.is_multiple_of(2) || used + 1 != bytes {
                        return Err(invalid());
                    }
                    input.seek(SeekFrom::Start(start + used))?;
                    if read::<1>(input)? != [0] {
                        return Err(invalid());
                    }
                }
                data = Some(format.layout(start + skip, samples, Some(frames))?);
            }
            b"FVER" | b"COMM" | b"SSND" => return Err(invalid()),
            _ => {}
        }
    }
    if cursor != end || aifc != version {
        return Err(invalid());
    }
    data.ok_or_else(invalid)
}
