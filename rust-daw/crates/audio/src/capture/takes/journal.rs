// SPDX-License-Identifier: GPL-3.0-or-later
//! Punched files carry a fixed-size rdtk chunk before data. Two alternating
//! receipts retain the last intact prefix if the process exits during a write.
//! Only worker/control threads read or update this chunk.
use super::{Config, Plan, Punch, bwf};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
};

pub(super) const AT: usize = bwf::HEADER - 8;
const META: usize = 48;
const SLOT: usize = 8 + 32;
pub(super) const SIZE: usize = META + 2 * SLOT;
const GROUP: usize = 8 + 32;

pub(super) fn size(plan: Plan) -> usize {
    if !plan.journal {
        0
    } else if plan.group.is_some() {
        SIZE + GROUP
    } else {
        SIZE
    }
}

fn metadata(plan: Plan) -> [u8; META] {
    let mut bytes = [0; META];
    bytes[..4].copy_from_slice(b"rdtk");
    bytes[4..8].copy_from_slice(&((SIZE - 8) as u32).to_le_bytes());
    bytes[8..16].copy_from_slice(b"Radour01");
    bytes[16..20].copy_from_slice(&plan.config.rate.to_le_bytes());
    bytes[20..22].copy_from_slice(&plan.config.channels.to_le_bytes());
    if plan.group.is_some() {
        bytes[22..24].copy_from_slice(b"GP");
    }
    bytes[24..32].copy_from_slice(&plan.punch.start.to_le_bytes());
    bytes[32..40].copy_from_slice(&plan.punch.end.unwrap_or(-1).to_le_bytes());
    bytes[40..48].copy_from_slice(&plan.punch.repeat_every.unwrap_or(-1).to_le_bytes());
    bytes
}

fn receipt(plan: Plan, frames: u64, hash: blake3::Hash) -> [u8; SLOT] {
    let mut bytes = [0; SLOT];
    let mut tag = blake3::Hasher::new();
    tag.update(&metadata(plan))
        .update(&frames.to_le_bytes())
        .update(hash.as_bytes());
    if let Some(binding) = plan.group {
        tag.update(binding.as_bytes());
    }
    bytes[..8].copy_from_slice(&frames.to_le_bytes());
    bytes[8..].copy_from_slice(tag.finalize().as_bytes());
    bytes
}

pub(super) fn append(out: &mut Vec<u8>, plan: Plan, frames: u64, hash: Option<blake3::Hash>) {
    if plan.journal {
        let record = hash.map_or([0; SLOT], |hash| receipt(plan, frames, hash));
        out.extend_from_slice(&metadata(plan));
        out.extend_from_slice(&record);
        out.extend_from_slice(&record);
        if let Some(binding) = plan.group {
            out.extend_from_slice(b"rdgp");
            out.extend_from_slice(&32u32.to_le_bytes());
            out.extend_from_slice(binding.as_bytes());
        }
    }
}

pub(super) struct Checkpoints {
    file: File,
    plan: Plan,
    slot: usize,
    next: u64,
    last: u64,
}

impl Checkpoints {
    pub fn new(plan: Plan, file: &File) -> io::Result<Option<Self>> {
        if !plan.journal {
            return Ok(None);
        }
        file.try_lock()?;
        Ok(Some(Self {
            file: file.try_clone()?,
            plan,
            slot: 0,
            next: 1,
            last: 0,
        }))
    }

    pub fn update(&mut self, frames: u64, digest: &blake3::Hasher) -> io::Result<()> {
        if frames >= self.next {
            self.keep_prefix(frames, digest)?;
        }
        Ok(())
    }

    /// The ordinary quarter-second cadence need not delay a final receipt
    /// on a short write or a failed flush. Never overwrite the most recent
    /// intact slot. A complete prefix may still be recoverable on restart.
    pub fn keep_prefix(&mut self, frames: u64, digest: &blake3::Hasher) -> io::Result<()> {
        if frames > self.last {
            let at = AT + META + self.slot * SLOT;
            self.file
                .write_all_at(&receipt(self.plan, frames, digest.finalize()), at as u64)?;
            self.slot ^= 1;
            self.last = frames;
            self.next = frames + u64::from(self.plan.config.rate) / 4;
        }
        Ok(())
    }
}

/// Update one receipt at a time before changing the WAV lengths. Never
/// rewrite the immutable schedule during finalization.
pub(super) fn seal(file: &File, header: &[u8]) -> io::Result<()> {
    for slot in [1, 0] {
        let at = AT + META + slot * SLOT;
        file.write_all_at(&header[at..at + SLOT], at as u64)?;
    }
    file.write_all_at(&header[..AT], 0)?;
    // After an optional immutable rdgp binding only the data size changes.
    let data = header.len() - 8;
    file.write_all_at(&header[data..], data as u64)
}

fn parse(file: &File, bytes: &[u8; SIZE]) -> io::Result<Plan> {
    let word = |at| i64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let optional = |at| (word(at) != -1).then(|| word(at));
    let punch = Punch {
        start: word(24),
        end: optional(32),
        repeat_every: optional(40),
    };
    // Callback capacity isn't session metadata. No queue is allocated here.
    let config = Config {
        rate: u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
        channels: u16::from_le_bytes(bytes[20..22].try_into().unwrap()),
        start: punch.start,
        end: None,
        max_block: 1,
        queue_frames: 1,
    };
    let mut plan = Plan::new(config, Some(punch)).map_err(|_| ErrorKind::InvalidData)?;
    if &bytes[22..24] == b"GP" {
        let mut group = [0; GROUP];
        file.read_exact_at(&mut group, (AT + SIZE) as u64)?;
        if &group[..4] != b"rdgp" || group[4..8] != 32u32.to_le_bytes() {
            return Err(ErrorKind::InvalidData.into());
        }
        plan.group = Some(blake3::Hash::from_bytes(group[8..].try_into().unwrap()));
    }
    if bytes[..META] != metadata(plan) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(plan)
}

pub(super) fn read(file: &mut File, finalized: bool) -> io::Result<(Plan, u64, blake3::Hash)> {
    read_limited(file, finalized, file.metadata()?.len(), u64::MAX)
}

// Validate the same Float32 contract as capture, even for a hand-crafted
// file with a matching checksum. A torn newest prefix can still fall back
// to the older receipt.
pub(super) fn pcm_hash(file: &mut File, bytes: u64) -> io::Result<Option<blake3::Hash>> {
    let mut remaining = bytes;
    let mut digest = blake3::Hasher::new();
    let mut buffer = vec![0; 65536];
    while remaining > 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        let part = &mut buffer[..n];
        file.read_exact(part)?;
        if !part
            .as_chunks::<4>()
            .0
            .iter()
            .all(|&x| super::super::valid_sample(f32::from_le_bytes(x)))
        {
            return Ok(None);
        }
        digest.update(part);
        remaining -= n as u64;
    }
    Ok(Some(digest.finalize()))
}

pub(super) fn read_limited(
    file: &mut File,
    finalized: bool,
    file_bytes: u64,
    max_passes: u64,
) -> io::Result<(Plan, u64, blake3::Hash)> {
    let mut bytes = [0; SIZE];
    file.read_exact_at(&mut bytes, AT as u64)?;
    let plan = parse(file, &bytes)?;
    let offset = bwf::header_size(plan) as u64;
    let available = file_bytes.saturating_sub(offset);
    let stride = u64::from(plan.config.channels) * 4;
    let records = bytes[META..].as_chunks::<SLOT>().0;
    let mut slots = [&records[0], &records[1]];
    let frames = |record: &[u8; SLOT]| u64::from_le_bytes(record[..8].try_into().unwrap());
    slots.sort_by_key(|r| std::cmp::Reverse(frames(r)));
    let same = slots[0] == slots[1];
    if finalized && !same {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "Unsealed pass table",
        ));
    }
    for slot in slots.into_iter().take(if same { 1 } else { 2 }) {
        let n = frames(slot);
        if n == 0 || n > available / stride || n > plan.punch.before(i64::MAX) {
            continue;
        }
        let too_many = plan.table(n).len() > max_passes;
        let pass_limit = || io::Error::new(ErrorKind::FileTooLarge, "Capture exceeds pass limit");
        if finalized && too_many {
            return Err(pass_limit());
        }
        file.seek(SeekFrom::Start(offset))?;
        let Some(hash) = pcm_hash(file, n * stride)? else {
            continue;
        };
        if *slot != receipt(plan, n, hash) {
            continue;
        }
        // A valid but over-budget pending receipt is never silently
        // shortened to the previous receipt.
        if too_many {
            return Err(pass_limit());
        }
        if finalized {
            // An earlier receipt must never turn a truncated final take
            // into a successful shorter take. Salvage is explicit.
            bwf::verify(file, plan, n, hash)?;
        }
        return Ok((plan, n, hash));
    }
    Err(io::Error::new(
        ErrorKind::InvalidData,
        "No intact capture checkpoint",
    ))
}
