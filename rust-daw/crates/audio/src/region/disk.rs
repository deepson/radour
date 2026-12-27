// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline and worker-side playback of a prepared playlist from open WAV
//! sources. Every channel mapping is explicit, including mono duplication.
//! The realtime consumer only sees completed pages in read_ahead::Playback.
use super::playlist::{PreparedPlaylist, ReadError};
use crate::read_ahead::{Error, FillError, Worker};
use crate::wave::WaveLayout;
use std::io::{self, Read, Seek};

#[derive(Clone, Copy, Debug)]
pub struct Channel {
    pub file: usize,
    pub channel: u16,
    /// First source frame for region-relative time zero.
    pub offset: u64,
    /// Source gain is applied *before* envelope, region gain and fades.
    pub gain: f32,
}

pub struct DiskPlaylist<F> {
    plan: PreparedPlaylist,
    channels: usize,
    files: Vec<(F, WaveLayout)>,
    inputs: Vec<Vec<Channel>>,
    bytes: Vec<u8>,
    source: Vec<f32>,
    gain: Vec<f32>,
}

#[derive(Debug)]
pub enum PrepareError {
    Dimensions,
    File(usize, io::Error),
    Rate(usize),
    Mapping(usize),
}

impl<F: Read + Seek> DiskPlaylist<F> {
    /// Each input row has the same index as its original placement, regardless
    /// of layer order, mute or overlap. Validate even currently inaudible rows.
    pub fn new(
        plan: PreparedPlaylist,
        files: Vec<F>,
        inputs: Vec<Vec<Channel>>,
        rate: u32,
        channels: usize,
        page_frames: usize,
    ) -> Result<Self, PrepareError> {
        if inputs.len() != plan.regions.len()
            || !(8000..=384000).contains(&rate)
            || !(1..=64).contains(&channels)
            || !(1..=65536).contains(&page_frames)
        {
            return Err(PrepareError::Dimensions);
        }
        let mut sources = Vec::with_capacity(files.len());
        let mut bytes = 0;
        for (i, mut f) in files.into_iter().enumerate() {
            let layout = WaveLayout::inspect(&mut f).map_err(|e| PrepareError::File(i, e))?;
            if layout.rate() != rate {
                return Err(PrepareError::Rate(i));
            }
            bytes = bytes.max(
                layout
                    .scratch_bytes(page_frames)
                    .ok_or(PrepareError::Dimensions)?,
            );
            sources.push((f, layout));
        }
        for (i, (r, row)) in plan.regions.iter().zip(&inputs).enumerate() {
            if row.len() != channels
                || row.iter().any(|c| {
                    !c.gain.is_finite()
                        || sources.get(c.file).is_none_or(|(_, layout)| {
                            c.channel >= layout.channels()
                                || c.offset
                                    .checked_add(r.region.length as u64)
                                    .is_none_or(|end| end > layout.frames())
                        })
                })
            {
                return Err(PrepareError::Mapping(i));
            }
        }
        Ok(Self {
            plan,
            channels,
            files: sources,
            inputs,
            bytes: vec![0; bytes],
            source: vec![0.; page_frames],
            gain: vec![0.; page_frames],
        })
    }

    /// Read one channel on the worker, including silence between clips.
    /// On any failure suppress the complete channel, including prior layers.
    pub fn read(
        &mut self,
        channel: usize,
        start: i64,
        out: &mut [f32],
    ) -> Result<(), ReadError<io::Error>> {
        if channel >= self.channels
            || out.len() > self.source.len()
            || start < 0
            || start.checked_add(out.len() as i64).is_none()
        {
            out.fill(0.);
            return Err(ReadError::InvalidBlock);
        }
        self.plan.read(
            start,
            out,
            &mut self.source,
            &mut self.gain,
            |i, pos, buf| {
                let c = self.inputs[i][channel];
                let (f, layout) = &mut self.files[c.file];
                layout.read_channel(f, c.channel, c.offset + pos as u64, buf, &mut self.bytes)?;
                for v in buf.iter_mut() {
                    *v *= c.gain;
                    if !v.is_finite() {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                }
                Ok(buf.len())
            },
        )?;
        if out.iter().any(|s| !s.is_finite()) {
            out.fill(0.);
            return Err(ReadError::InvalidBlock);
        }
        Ok(())
    }

    /// Publish all channels atomically. No partial data on a failed seek.
    pub fn fill(&mut self, worker: &mut Worker) -> Result<bool, FillError<ReadError<io::Error>>> {
        if self.channels != worker.channels() || self.source.len() < worker.page_frames() {
            return Err(FillError::Queue(Error::InvalidBuffer));
        }
        worker.fill(|channel, at, out| {
            self.read(channel, at, out)?;
            Ok(out.len())
        })
    }
}
