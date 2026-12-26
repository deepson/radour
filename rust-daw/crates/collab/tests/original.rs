// SPDX-License-Identifier: GPL-3.0-or-later
use daw_collab::*;
use std::num::{NonZeroU16, NonZeroU32};

const RATE: NonZeroU32 = NonZeroU32::new(44_100).unwrap();
const MONO: NonZeroU16 = NonZeroU16::MIN;
const STEREO: NonZeroU16 = NonZeroU16::new(2).unwrap();

#[test]
fn digest_matches_little_endian_bytes_including_partial_last_chunk() {
    // Independent byte fixture: no PCM encoder from the crate in the oracle.
    let bytes: Vec<u8> = (0..=250).cycle().take(4104).collect();
    let samples: Vec<_> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let source = OriginalPcm::from_interleaved(RATE, STEREO, &samples).unwrap();
    assert_eq!(source.blake3, *blake3::hash(&bytes).as_bytes());
    assert_eq!(source.frames.get(), 513);
    let received = samples.clone();
    let verified = source.verify(RATE, STEREO, &received).unwrap();
    assert_eq!(verified.source(), source);
    assert!(
        verified
            .samples()
            .iter()
            .zip(&samples)
            .all(|(a, b)| a.to_bits() == b.to_bits())
    );
    // BLAKE3's 1024-byte test vector with bytes i mod 251.
    let mono = OriginalPcm::from_interleaved(RATE, MONO, &samples[..256]).unwrap();
    assert_eq!(
        blake3::Hash::from(mono.blake3).to_hex().as_str(),
        "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7"
    );
}

#[test]
fn verify_rejects_bad_format_swapped_channels_and_every_single_bit_change() {
    let samples = [-0.0, 0.0, 0.5, -0.5];
    let expected = OriginalPcm::from_interleaved(RATE, STEREO, &samples).unwrap();
    let other = NonZeroU32::new(48_000).unwrap();
    assert_eq!(
        expected.verify(other, STEREO, &samples).unwrap_err(),
        PcmError::SampleRate
    );
    assert_eq!(
        expected.verify(RATE, MONO, &samples).unwrap_err(),
        PcmError::Channels
    );
    for n in 0..4 {
        assert_eq!(
            expected.verify(RATE, STEREO, &samples[..n]).unwrap_err(),
            PcmError::Frames
        );
    }
    assert_eq!(
        OriginalPcm::from_interleaved(RATE, MONO, &[]),
        Err(PcmError::Frames)
    );
    assert_eq!(
        OriginalPcm::from_interleaved(RATE, STEREO, &samples[..3]),
        Err(PcmError::Frames)
    );
    let mut swapped = samples;
    for frame in swapped.as_chunks_mut::<2>().0 {
        frame.swap(0, 1);
    }
    assert_eq!(
        expected.verify(RATE, STEREO, &swapped).unwrap_err(),
        PcmError::Hash
    );
    for index in 0..samples.len() {
        for bit in 0..32 {
            let mut corrupted = samples;
            corrupted[index] = f32::from_bits(samples[index].to_bits() ^ (1 << bit));
            assert_eq!(
                expected.verify(RATE, STEREO, &corrupted).unwrap_err(),
                PcmError::Hash
            );
        }
    }
    assert!(expected.verify(RATE, STEREO, &samples).is_ok());
}

#[test]
fn only_visible_current_original_is_resolved_after_rejoin() {
    let project = Project {
        id: ProjectId(8),
        sample_rate: 48_000.try_into().unwrap(),
    };
    let (mut a, mut b) = (
        Replica::new(project, ActorId(1)),
        Replica::new(project, ActorId(2)),
    );
    let old = OriginalPcm::from_interleaved(RATE, MONO, &[0.25]).unwrap();
    let new = OriginalPcm::from_interleaved(RATE, MONO, &[0.5]).unwrap();
    let take = a.create(Change::Source(old)).unwrap().target;
    b.apply(a.edit(take, Change::Source(new)).unwrap()).unwrap();
    assert_eq!(b.source(take), None);
    a.reconcile(&mut b).unwrap();
    assert_eq!(b.source(take), Some(new));
    assert_eq!(
        b.source(take)
            .unwrap()
            .verify(RATE, MONO, &[0.25])
            .unwrap_err(),
        PcmError::Hash
    );
    assert!(b.source(take).unwrap().verify(RATE, MONO, &[0.5]).is_ok());
    a.edit(take, Change::Removed(true)).unwrap();
    a.reconcile(&mut b).unwrap();
    assert_eq!(b.source(take), None);
}
