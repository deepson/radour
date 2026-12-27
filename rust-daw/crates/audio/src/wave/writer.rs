// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline WAV/RF64, AIFF/AIFC, CAF and Wave64 export with an exact frame count known up front.
//! Supply a fresh, empty staging sink. Only publish it after [WaveWriter::finish]
//! succeeds and the caller's own durability and source checks have passed.
//! This is separate from capture, which must seal an initially unknown length.
use super::Encoding;
use std::io::{self, ErrorKind, Write};

mod header;

/// Choose the file container explicitly. Only WAV carries BWF TimeReference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Container {
    /// RIFF or RF64 depending on the exact file size.
    Wav,
    /// AIFF for integers, AIFC fl32 for floating point, all big-endian.
    Aiff,
    /// CAF v1 with interleaved little-endian LPCM.
    Caf,
    /// Sony Wave64. Distinct from RF64.
    Wave64,
}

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

#[must_use = "finish the staged audio file before publishing it"]
pub struct WaveWriter<W> {
    sink: W,
    spec: Spec,
    report: Report,
    pad: bool,
    big_endian: bool,
    failed: bool,
    states: Option<[u64; 64]>,
    buffer: Vec<u8>,
}

impl<W: Write> WaveWriter<W> {
    pub fn new(sink: W, spec: Spec) -> io::Result<Self> {
        Self::new_in(sink, spec, Container::Wav)
    }

    /// Validate the complete format before writing any bytes to a fresh sink.
    pub fn new_in(mut sink: W, spec: Spec, container: Container) -> io::Result<Self> {
        let size = spec.size(container)?;
        let mut buffer = Vec::with_capacity(BUFFER);
        spec.header(&mut buffer, container, &size);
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
            pad: size.pad,
            big_endian: container == Container::Aiff,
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
                    "Non-finite PCM sample",
                ));
            }
            if self.spec.encoding == Encoding::F32 {
                let bytes = if self.big_endian {
                    sample.to_be_bytes()
                } else {
                    sample.to_le_bytes()
                };
                self.buffer.extend_from_slice(&bytes);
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
                if self.big_endian {
                    self.buffer
                        .extend_from_slice(&code.to_be_bytes()[4 - width..]);
                } else {
                    self.buffer.extend_from_slice(&code.to_le_bytes()[..width]);
                }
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
