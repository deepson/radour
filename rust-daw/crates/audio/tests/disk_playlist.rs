// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::{
    read_ahead::{Error, FillError, prepare},
    region::{
        PreparedRegion, RegionControls,
        disk::{Channel, DiskPlaylist, PrepareError},
        playlist::{Placement, PreparedPlaylist, ReadError},
    },
};
use std::io::Cursor;
type Reader = Cursor<Vec<u8>>;

fn source(values: &[f32]) -> Reader {
    let mut dest = Cursor::new(Vec::new());
    let mut w = hound::WavWriter::new(
        &mut dest,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    for &v in values {
        w.write_sample(v).unwrap()
    }
    w.finalize().unwrap();
    dest
}
fn prepare_track(values: &[f32], right: Channel) -> Result<DiskPlaylist<Reader>, PrepareError> {
    let region = PreparedRegion::new(RegionControls {
        length: 3,
        ticks_per_sample: 5880,
        scale: 0.5,
        opaque: true,
        envelope: None,
        fade_in: None,
        fade_out: None,
    })
    .unwrap();
    let plan = PreparedPlaylist::new(
        vec![Placement {
            start: 1,
            layer: 0,
            audible: true,
            fades: [0, 0],
            region,
        }],
        8,
    )
    .unwrap();
    DiskPlaylist::new(
        plan,
        vec![source(&[0., 2., 4., 6.]), source(values)],
        vec![vec![
            Channel {
                file: 0,
                channel: 0,
                offset: 1,
                gain: 2.,
            },
            right,
        ]],
        48000,
        2,
        8,
    )
}
const RIGHT: Channel = Channel {
    file: 1,
    channel: 0,
    offset: 0,
    gain: -0.5,
};

#[test]
fn separate_files_trim_gain_gaps_and_mono_fanout() {
    for (right, expected) in [
        (RIGHT, [0., -0.25, -0.5, -0.75, 0.]),
        (Channel { file: 0, ..RIGHT }, [0., -0., -0.5, -1., 0.]),
    ] {
        let mut disk = prepare_track(&[1., 2., 3.], right).unwrap();
        let (mut worker, mut stream) = prepare(2, 5, 2).unwrap();
        let pass = worker.locate(0).unwrap();
        assert!(disk.fill(&mut worker).unwrap());
        let mut a = [9.; 5];
        let mut b = [9.; 5];
        stream.render(pass, 0, &mut [&mut a, &mut b]).unwrap();
        assert_eq!(a, [0., 2., 4., 6., 0.]);
        assert_eq!(b, expected);
    }
}
#[test]
fn incompatible_mappings_and_corrupt_samples_are_rejected() {
    for bad in [
        Channel { file: 2, ..RIGHT },
        Channel {
            channel: 1,
            ..RIGHT
        },
        Channel { offset: 1, ..RIGHT },
        Channel {
            offset: u64::MAX,
            ..RIGHT
        },
        Channel {
            gain: f32::NAN,
            ..RIGHT
        },
    ] {
        assert!(matches!(
            prepare_track(&[1., 2., 3.], bad),
            Err(PrepareError::Mapping(0))
        ));
    }
    let mut disk = prepare_track(&[1., f32::NAN, 3.], RIGHT).unwrap();
    let (mut mono, _) = prepare(1, 8, 2).unwrap();
    assert!(matches!(
        disk.fill(&mut mono),
        Err(FillError::Queue(Error::InvalidBuffer))
    ));
    let (mut worker, mut stream) = prepare(2, 8, 2).unwrap();
    let pass = worker.locate(0).unwrap();
    assert!(matches!(
        disk.fill(&mut worker),
        Err(FillError::Source {
            channel: 1,
            start: 0,
            error: ReadError::Source { index: 0, .. }
        })
    ));
    assert_eq!(stream.prime(pass, 0), Err(Error::Starved));
    let mut output = [42.; 8];
    assert!(disk.read(1, 0, &mut output).is_err());
    assert_eq!(output, [0.; 8]);
}
