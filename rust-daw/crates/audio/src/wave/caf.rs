// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Encoding, Endian, Format, MAX_CHUNKS, WaveLayout, chunk_end, chunk_start, invalid, read,
};
use std::io::{self, Read, Seek, SeekFrom};

fn description(input: &mut impl Read) -> io::Result<Format> {
    let rate = f64::from_be_bytes(read(input)?);
    if rate.fract() != 0. || read::<4>(input)? != *b"lpcm" {
        return Err(invalid());
    }
    // CAF LPCM uses only two flags: float (bit 0) and little endian (bit 1).
    // Only the samples change endianness. Container fields remain big endian.
    let flags = u32::from_be_bytes(read(input)?);
    let packet_bytes = u32::from_be_bytes(read(input)?);
    let packet_frames = u32::from_be_bytes(read(input)?);
    let channels = u32::from_be_bytes(read(input)?);
    let bits = u32::from_be_bytes(read(input)?);
    let encoding = if flags & 1 == 0 {
        Encoding::signed(bits)?
    } else {
        Encoding::float(bits)?
    };
    let endian = if flags & 2 == 0 {
        Endian::Big
    } else {
        Endian::Little
    };
    let fmt = Format::new(rate as u32, channels, encoding, endian)?;
    if flags > 3 || packet_frames != 1 || packet_bytes != fmt.stride() as u32 {
        return Err(invalid());
    }
    Ok(fmt)
}

pub(super) fn inspect(input: &mut (impl Read + Seek), end: u64) -> io::Result<WaveLayout> {
    if read::<4>(input)? != [0, 1, 0, 0]
        || read::<4>(input)? != *b"desc"
        || i64::from_be_bytes(read(input)?) != 32
    {
        return Err(invalid());
    }
    let fmt = description(input)?;
    let mut cursor = 52;
    let mut data = None;
    let mut count = None;
    for _ in 1..MAX_CHUNKS {
        if cursor == end {
            break;
        }
        let start = chunk_start(input, cursor, 12, end)?;
        let key = read::<4>(input)?;
        let bytes = match i64::from_be_bytes(read(input)?) {
            -1 if key == *b"data" => end - start,
            n if n >= 0 => n as u64,
            _ => return Err(invalid()),
        };
        // CAF chunks need no alignment, even after odd-length metadata.
        cursor = chunk_end(start, bytes, 1, end)?;
        match &key {
            b"data" if data.is_none() && bytes >= 4 => {
                // Exclude the edit counter and libsndfile's optional final pad.
                data = Some((start + 4, bytes - 4));
                if bytes % 2 == 1 && end - cursor == 1 {
                    input.seek(SeekFrom::Start(cursor))?;
                    if read::<1>(input)? != [0] {
                        return Err(invalid());
                    }
                    cursor = end;
                }
            }
            b"pakt" if count.is_none() && bytes == 24 => {
                let packets = u64::from_be_bytes(read(input)?);
                let valid = u64::from_be_bytes(read(input)?);
                // No priming or remainder frames in the supported layout.
                if packets != valid || read::<8>(input)? != [0; 8] {
                    return Err(invalid());
                }
                count = Some(valid);
            }
            b"desc" | b"data" | b"pakt" => return Err(invalid()),
            _ => {}
        }
    }
    if cursor != end {
        return Err(invalid());
    }
    let (start, bytes) = data.ok_or_else(invalid)?;
    fmt.layout(start, bytes, count)
}
