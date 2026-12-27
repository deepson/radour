// SPDX-License-Identifier: GPL-3.0-or-later
//! Streaming variant of desktop/src/ardour/take/bwf.rs. Reserve space for
//! RF64 upfront. No payload move, guessed speaker layout or 32-bit wrap.
use super::{Plan, journal};
use crate::wave::{Encoding, WaveLayout};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use tempfile::NamedTempFile;

pub(super) const HEADER: usize = 12 + 36 + 26 + 12 + 610 + 8;

pub(super) fn header_size(plan: Plan) -> usize {
    HEADER + journal::size(plan)
}

fn header(plan: Plan, frames: u64, hash: Option<blake3::Hash>) -> io::Result<Vec<u8>> {
    let config = plan.config;
    let alignment = config.channels * 4;
    let bytes = frames
        .checked_mul(u64::from(alignment))
        .ok_or(ErrorKind::FileTooLarge)?;
    let len = bytes
        .checked_add(header_size(plan) as u64 - 8)
        .ok_or(ErrorKind::FileTooLarge)?;
    let mut out = Vec::with_capacity(header_size(plan));
    if len < u64::from(u32::MAX) {
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEJUNK");
        out.extend_from_slice(&28u32.to_le_bytes());
        out.extend_from_slice(&[0; 28]);
    } else {
        out.extend_from_slice(b"RF64");
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(b"WAVEds64");
        out.extend_from_slice(&28u32.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&bytes.to_le_bytes());
        out.extend_from_slice(&frames.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(b"fmt ");
    // Match desktop BWF interchange. Inputs have physical ordinals, not
    // inferred surround-speaker roles or an invalid zero speaker mask.
    out.extend_from_slice(&18u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes()); // WAVE_FORMAT_IEEE_FLOAT
    out.extend_from_slice(&config.channels.to_le_bytes());
    out.extend_from_slice(&config.rate.to_le_bytes());
    out.extend_from_slice(&(config.rate * u32::from(alignment)).to_le_bytes());
    out.extend_from_slice(&alignment.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(b"fact");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&u32::try_from(frames).unwrap_or(u32::MAX).to_le_bytes());
    let mut bext = [0; 602];
    bext[..11].copy_from_slice(b"Radour take");
    bext[256..262].copy_from_slice(b"Radour");
    // BEXT v0 TimeReference, both low and high words, in session frames.
    bext[338..346].copy_from_slice(&plan.punch.start.to_le_bytes());
    out.extend_from_slice(b"bext");
    out.extend_from_slice(&(bext.len() as u32).to_le_bytes());
    out.extend_from_slice(&bext);
    journal::append(&mut out, plan, frames, hash);
    out.extend_from_slice(b"data");
    let size = if len < u64::from(u32::MAX) {
        bytes as u32
    } else {
        u32::MAX
    };
    out.extend_from_slice(&size.to_le_bytes());
    debug_assert_eq!(out.len(), header_size(plan));
    Ok(out)
}

pub(super) fn begin(stage: &mut NamedTempFile, plan: Plan) -> io::Result<()> {
    stage.write_all(&header(plan, 0, None)?)
}

pub(super) fn seal(
    stage: &mut NamedTempFile,
    plan: Plan,
    frames: u64,
    hash: blake3::Hash,
) -> io::Result<()> {
    let bytes = header(plan, frames, Some(hash))?;
    // Verify from a separately opened handle before changing either receipt.
    // Equal write counts and a valid RIFF length do not establish that the
    // last channel or sector contains the input samples. On corruption an
    // earlier intact checkpoint must remain available for explicit salvage.
    stage.as_file().sync_data()?;
    let mut stored = stage.reopen()?;
    let offset = bytes.len() as u64;
    let payload = frames
        .checked_mul(u64::from(plan.config.channels) * 4)
        .ok_or(ErrorKind::FileTooLarge)?;
    stored.seek(SeekFrom::Start(offset))?;
    if stored.metadata()?.len().checked_sub(offset) != Some(payload)
        || journal::pcm_hash(&mut stored, payload)? != Some(hash)
    {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "BWF payload verification failed",
        ));
    }
    drop(stored);
    if plan.journal {
        journal::seal(stage.as_file(), &bytes)?;
    } else {
        stage.rewind()?;
        stage.write_all(&bytes)?;
    }
    stage.as_file().sync_all()?;
    // reopen() also checks that the name still refers to our open file.
    verify(&mut stage.reopen()?, plan, frames, hash)
}

pub(super) fn verify(
    file: &mut std::fs::File,
    plan: Plan,
    frames: u64,
    hash: blake3::Hash,
) -> io::Result<()> {
    let config = plan.config;
    let bytes = header(plan, frames, Some(hash))?;
    let mut observed = vec![0; header_size(plan)];
    file.rewind()?;
    file.read_exact(&mut observed)?;
    let layout = WaveLayout::inspect(file)?;
    if observed.as_slice() != bytes
        || layout.frames() != frames
        || layout.rate() != config.rate
        || layout.channels() != config.channels
        || layout.encoding() != Encoding::F32
    {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "BWF verification failed",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_to_rf64_includes_header_and_reuses_padding() {
        let config = crate::capture::takes::Config {
            rate: 48000,
            channels: 8,
            start: 17,
            max_block: 1,
            queue_frames: 8,
            end: None,
        };
        let last = (u64::from(u32::MAX) - HEADER as u64 + 8) / 32;
        let plan = Plan::new(config, None).unwrap();
        let small = header(plan, last, None).unwrap();
        assert_eq!(&small[..4], b"RIFF");
        assert_eq!(&small[12..16], b"JUNK");
        for frames in [last + 1, u64::from(u32::MAX) + 99] {
            let large = header(plan, frames, None).unwrap();
            assert_eq!(large.len(), small.len());
            assert_eq!(&large[..4], b"RF64");
            assert_eq!(&large[12..16], b"ds64");
            assert_eq!(
                &large[20..28],
                (frames * 32 + HEADER as u64 - 8).to_le_bytes()
            );
            assert_eq!(&large[28..36], (frames * 32).to_le_bytes());
            assert_eq!(&large[36..44], frames.to_le_bytes());
            assert_eq!(&large[HEADER - 4..], u32::MAX.to_le_bytes());
        }
        assert!(header(plan, u64::MAX, None).is_err());
    }
}
