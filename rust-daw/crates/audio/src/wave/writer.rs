// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline WAV/RF64 export with an exact frame count known up front.
//! Supply a fresh, empty staging sink. Only publish it after [WaveWriter::finish]
//! succeeds and the caller's own durability and source checks have passed.
//! This is separate from capture, which must seal an initially unknown length.
use super::{Encoding, Endian, Format};
use std::io::{self, ErrorKind, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spec {
    pub rate: u32,
    pub channels: u16,
    pub frames: u64,
    /// F32, I16 or I24.
    pub encoding: Encoding,
    /// BWF v0 TimeReference, in output frames. None omits the bext chunk.
    pub time_reference: Option<u64>,
    /// Enable reproducible triangular dither for integer output only.
    pub tpdf_seed: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub frames: u64,
    pub rf64: bool,
    /// In-range samples whose rounded integer code (including any dither)
    /// exceeded a rail. +1.0, for example, maps to the largest positive code.
    pub saturated_samples: u64,
}

struct Size {
    file: u64,
    data: u64,
    rf64: bool,
}

impl Spec {
    /// Exact byte count, including any RF64 ds64 chunk and final word padding.
    pub fn file_bytes(&self) -> io::Result<u64> {
        Ok(self.size()?.file)
    }

    fn size(&self) -> io::Result<Size> {
        let format = Format::new(
            self.rate,
            u32::from(self.channels),
            self.encoding,
            Endian::Little,
        )
        .map_err(|_| ErrorKind::InvalidInput)?;
        if self.frames == 0
            || !matches!(self.encoding, Encoding::F32 | Encoding::I16 | Encoding::I24)
            || (self.encoding == Encoding::F32 && self.tpdf_seed.is_some())
            || self.time_reference.is_some_and(|at| {
                at.checked_add(self.frames)
                    .is_none_or(|end| end > i64::MAX as u64)
            })
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let data = self
            .frames
            .checked_mul(format.stride() as u64)
            .ok_or(ErrorKind::FileTooLarge)?;
        // RIFF + fmt + data header. Float also has cbSize and a fact chunk.
        let mut header = if self.encoding == Encoding::F32 {
            58
        } else {
            44
        };
        if self.time_reference.is_some() {
            header += 610;
        }
        let file = data
            .checked_add(header + (data & 1))
            .ok_or(ErrorKind::FileTooLarge)?;
        let rf64 = file > u64::from(u32::MAX);
        let file = file
            .checked_add(if rf64 { 36 } else { 0 })
            .filter(|&n| n <= i64::MAX as u64)
            .ok_or(ErrorKind::FileTooLarge)?;
        Ok(Size { file, data, rf64 })
    }

    fn header(&self, out: &mut Vec<u8>, size: &Size) {
        let len = size.file - 8;
        if size.rf64 {
            out.extend(b"RF64");
            out.extend(u32::MAX.to_le_bytes());
            out.extend(b"WAVEds64");
            out.extend(28u32.to_le_bytes());
            out.extend(len.to_le_bytes());
            out.extend(size.data.to_le_bytes());
            out.extend(self.frames.to_le_bytes());
            out.extend(0u32.to_le_bytes());
        } else {
            out.extend(b"RIFF");
            out.extend((len as u32).to_le_bytes());
            out.extend(b"WAVE");
        }
        // Match Radour's Float32 take headers. Keep physical channel order
        // without guessing speaker assignments from the channel count.
        let float = self.encoding == Encoding::F32;
        let width = self.encoding.width() as u16;
        let alignment = self.channels * width;
        out.extend(b"fmt ");
        out.extend(if float { 18u32 } else { 16 }.to_le_bytes());
        out.extend(if float { 3u16 } else { 1 }.to_le_bytes());
        out.extend(self.channels.to_le_bytes());
        out.extend(self.rate.to_le_bytes());
        out.extend((self.rate * u32::from(alignment)).to_le_bytes());
        out.extend(alignment.to_le_bytes());
        out.extend((8 * width).to_le_bytes());
        if float {
            out.extend(0u16.to_le_bytes());
            out.extend(b"fact");
            out.extend(4u32.to_le_bytes());
            out.extend(u32::try_from(self.frames).unwrap_or(u32::MAX).to_le_bytes());
        }
        if let Some(at) = self.time_reference {
            let mut bext = [0u8; 602];
            bext[..13].copy_from_slice(b"Radour export");
            bext[256..262].copy_from_slice(b"Radour");
            bext[338..346].copy_from_slice(&at.to_le_bytes());
            out.extend(b"bext");
            out.extend((bext.len() as u32).to_le_bytes());
            out.extend(bext);
        }
        out.extend(b"data");
        out.extend(
            if size.rf64 {
                u32::MAX
            } else {
                size.data as u32
            }
            .to_le_bytes(),
        );
        debug_assert_eq!(out.len() as u64 + size.data + (size.data & 1), size.file);
    }
}

// SplitMix64 for deterministic audio dither. Separate state per physical
// channel. Subtract two uniform 32-bit halves for +/- one quantisation step.
fn tpdf(state: &mut u64) -> f64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut x = *state;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (f64::from(x as u32) - f64::from((x >> 32) as u32)) / 4294967296.
}

const BUFFER: usize = 32768;

#[must_use = "finish the staged WAV before publishing it"]
pub struct WaveWriter<W> {
    sink: W,
    spec: Spec,
    report: Report,
    pad: bool,
    failed: bool,
    states: Option<[u64; 64]>,
    buffer: Vec<u8>,
}

impl<W: Write> WaveWriter<W> {
    pub fn new(mut sink: W, spec: Spec) -> io::Result<Self> {
        let size = spec.size()?;
        let mut buffer = Vec::with_capacity(BUFFER);
        spec.header(&mut buffer, &size);
        sink.write_all(&buffer)?;
        buffer.clear();
        Ok(Self {
            sink,
            spec,
            report: Report {
                frames: 0,
                rf64: size.rf64,
                saturated_samples: 0,
            },
            pad: size.data & 1 == 1,
            failed: false,
            states: spec
                .tpdf_seed
                .map(|seed| std::array::from_fn(|ch| seed.wrapping_add((ch as u64) << 58))),
            buffer,
        })
    }

    /// Append whole frames. Reject non-finite samples in all formats and
    /// integer export outside [-1, 1]. Any error invalidates this staging sink.
    pub fn write_interleaved(&mut self, pcm: &[f32]) -> io::Result<()> {
        let channels = usize::from(self.spec.channels);
        let frames = pcm
            .len()
            .is_multiple_of(channels)
            .then_some(pcm.len() / channels);
        self.append(frames, pcm.iter().copied())
    }

    /// Append the first `frames` samples of each plane, in supplied order.
    /// A final short block can reuse the same full-size channel buffers.
    pub fn write_planar(&mut self, planes: &[impl AsRef<[f32]>], frames: usize) -> io::Result<()> {
        let valid = planes.len() == usize::from(self.spec.channels)
            && planes.iter().all(|plane| plane.as_ref().len() >= frames);
        let pcm = (0..frames).flat_map(|i| planes.iter().map(move |plane| plane.as_ref()[i]));
        self.append(valid.then_some(frames), pcm)
    }

    fn append(&mut self, frames: Option<usize>, pcm: impl Iterator<Item = f32>) -> io::Result<()> {
        if self.failed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        self.failed = true;
        let frames = frames.ok_or(ErrorKind::InvalidInput)? as u64;
        if frames > self.spec.frames - self.report.frames {
            return Err(ErrorKind::InvalidInput.into());
        }
        let width = self.spec.encoding.width();
        let scale = if width == 2 { 32768 } else { 8388608 };
        for (i, sample) in pcm.enumerate() {
            if !sample.is_finite() {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Non-finite WAV sample",
                ));
            }
            if self.spec.encoding == Encoding::F32 {
                self.buffer.extend_from_slice(&sample.to_le_bytes());
            } else {
                if sample.abs() > 1. {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "Integer PCM exceeds full scale",
                    ));
                }
                let noise = match &mut self.states {
                    Some(states) => tpdf(&mut states[i % usize::from(self.spec.channels)]),
                    None => 0.,
                };
                let rounded =
                    (f64::from(sample) * f64::from(scale) + noise).round_ties_even() as i32;
                let code = rounded.clamp(-scale, scale - 1);
                self.report.saturated_samples += u64::from(code != rounded);
                self.buffer.extend_from_slice(&code.to_le_bytes()[..width]);
            }
            if self.buffer.len() + width > BUFFER {
                self.sink.write_all(&self.buffer)?;
                self.buffer.clear();
            }
        }
        self.report.frames += frames;
        self.failed = false;
        Ok(())
    }

    /// Complete the exact declared duration and flush the sink. File sync,
    /// atomic publication and removal of failed stages belong to the caller.
    pub fn finish(mut self) -> io::Result<Report> {
        if self.failed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        if self.report.frames != self.spec.frames {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        if self.pad {
            self.buffer.push(0);
        }
        self.sink.write_all(&self.buffer)?;
        self.sink.flush()?;
        Ok(self.report)
    }
}
