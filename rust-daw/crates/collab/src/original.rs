// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{Change, Field, ObjectId, OriginalPcm, Replica};
use core::num::{NonZeroU16, NonZeroU32, NonZeroU64};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PcmError {
    SampleRate,
    Channels,
    Frames,
    Hash,
}

/// A borrowed, immutable match for a specific source reference. Check the
/// reference again if the region may have changed during a transfer.
#[derive(Debug)]
pub struct VerifiedPcm<'a> {
    source: OriginalPcm,
    samples: &'a [f32],
}

impl VerifiedPcm<'_> {
    pub fn source(&self) -> OriginalPcm {
        self.source
    }

    pub fn samples(&self) -> &[f32] {
        self.samples
    }
}

impl Replica {
    /// The expected original for a visible region, independent of monitoring.
    pub fn source(&self, region: ObjectId) -> Option<OriginalPcm> {
        if !self.visible(region) {
            return None;
        }
        match self.get(region, Field::Source)?.change {
            Change::Source(original) => Some(original),
            _ => None,
        }
    }
}

impl OriginalPcm {
    /// Interleaved f32 in channel order, with no processing or conversion.
    /// The digest covers sample bytes only, as in daw-lab-core's pcm_id.
    pub fn from_interleaved(
        sample_rate: NonZeroU32,
        channels: NonZeroU16,
        samples: &[f32],
    ) -> Result<Self, PcmError> {
        Ok(Self {
            frames: frame_count(samples, channels)?,
            channels,
            sample_rate,
            blake3: digest(samples),
        })
    }

    /// Check the received format and bytes against the expected descriptor
    /// outside the audio loop. The source rate may differ from the project.
    pub fn verify<'a>(
        &self,
        sample_rate: NonZeroU32,
        channels: NonZeroU16,
        samples: &'a [f32],
    ) -> Result<VerifiedPcm<'a>, PcmError> {
        if self.sample_rate != sample_rate {
            return Err(PcmError::SampleRate);
        }
        if self.channels != channels {
            return Err(PcmError::Channels);
        }
        if self.frames != frame_count(samples, channels)? {
            return Err(PcmError::Frames);
        }
        if self.blake3 != digest(samples) {
            return Err(PcmError::Hash);
        }
        Ok(VerifiedPcm {
            source: *self,
            samples,
        })
    }
}

fn frame_count(samples: &[f32], channels: NonZeroU16) -> Result<NonZeroU64, PcmError> {
    let width = usize::from(channels.get());
    if !samples.len().is_multiple_of(width) {
        return Err(PcmError::Frames);
    }
    NonZeroU64::new((samples.len() / width) as u64).ok_or(PcmError::Frames)
}

fn digest(samples: &[f32]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    let mut bytes = [0; 4096];
    for chunk in samples.chunks(1024) {
        for (sample, dest) in chunk.iter().zip(bytes.as_chunks_mut::<4>().0) {
            dest.copy_from_slice(&sample.to_le_bytes());
        }
        hasher.update(&bytes[..4 * chunk.len()]);
    }
    *hasher.finalize().as_bytes()
}
