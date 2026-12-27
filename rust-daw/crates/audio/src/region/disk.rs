// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline and worker-side playback of a prepared playlist from open PCM or FLAC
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

enum Source<F> {
    Pcm(F, WaveLayout),
    #[cfg(unix)]
    Flac(Box<crate::wave::flac::FlacReader>),
}
impl<F: Read + Seek> Source<F> {
    fn pcm(mut file: F) -> io::Result<Self> {
        let layout = WaveLayout::inspect(&mut file)?;
        Ok(Self::Pcm(file, layout))
    }
    fn shape(&self) -> (u32, u16, u64) {
        match self {
            Self::Pcm(_, w) => (w.rate(), w.channels(), w.frames()),
            #[cfg(unix)]
            Self::Flac(f) => (f.rate(), f.channels(), f.frames()),
        }
    }
    fn read(
        &mut self,
        channel: u16,
        start: u64,
        out: &mut [f32],
        scratch: &mut [u8],
    ) -> io::Result<()> {
        match self {
            Self::Pcm(file, w) => w.read_channel(file, channel, start, out, scratch),
            #[cfg(unix)]
            Self::Flac(f) => f.read_channel(channel, start, out),
        }
    }
}
impl DiskPlaylist<std::fs::File> {
    /// Local sources opened once by the caller. A decode failure on a FLAC
    /// signature is final. No path is reopened if the source is replaced.
    pub fn from_files(
        plan: PreparedPlaylist,
        files: Vec<std::fs::File>,
        inputs: Vec<Vec<Channel>>,
        rate: u32,
        channels: usize,
        page_frames: usize,
    ) -> Result<Self, PrepareError> {
        Self::open(plan, files, inputs, rate, channels, page_frames, |file| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                let mut magic = [0; 4];
                file.read_exact_at(&mut magic, 0)?;
                if &magic == b"fLaC" {
                    let stream = crate::wave::flac::FlacReader::open(&file)?;
                    return Ok(Source::Flac(Box::new(stream)));
                }
            }
            Source::pcm(file)
        })
    }
}

pub struct DiskPlaylist<F> {
    plan: PreparedPlaylist,
    channels: usize,
    files: Vec<Source<F>>,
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
        Self::open(
            plan,
            files,
            inputs,
            rate,
            channels,
            page_frames,
            Source::pcm,
        )
    }
    fn open(
        plan: PreparedPlaylist,
        files: Vec<F>,
        inputs: Vec<Vec<Channel>>,
        rate: u32,
        channels: usize,
        page_frames: usize,
        open: impl Fn(F) -> io::Result<Source<F>>,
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
        for (i, file) in files.into_iter().enumerate() {
            let source = open(file).map_err(|e| PrepareError::File(i, e))?;
            if source.shape().0 != rate {
                return Err(PrepareError::Rate(i));
            }
            let scratch = match &source {
                Source::Pcm(_, w) => w
                    .scratch_bytes(page_frames)
                    .ok_or(PrepareError::Dimensions)?,
                #[cfg(unix)]
                Source::Flac(_) => 0,
            };
            bytes = bytes.max(scratch);
            sources.push(source);
        }
        for (i, (r, row)) in plan.regions.iter().zip(&inputs).enumerate() {
            if row.len() != channels
                || row.iter().any(|c| {
                    !c.gain.is_finite()
                        || sources.get(c.file).is_none_or(|source| {
                            let (_, width, frames) = source.shape();
                            c.channel >= width
                                || c.offset
                                    .checked_add(r.region.length as u64)
                                    .is_none_or(|end| end > frames)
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
                self.files[c.file].read(c.channel, c.offset + pos as u64, buf, &mut self.bytes)?;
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
