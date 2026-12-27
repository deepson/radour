// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::wave::{Encoding, WaveLayout};
use std::io::{Cursor, Write};
fn chunk(dst: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    dst.extend(name);
    dst.extend((body.len() as u32).to_le_bytes());
    dst.extend(body);
    if body.len() % 2 == 1 {
        dst.push(0)
    }
}
fn header(tag: u16, width: u16, channels: u16, extended: bool, rf: bool, size: u64) -> Vec<u8> {
    let stride = width * channels;
    let mut wav = Vec::new();
    if rf {
        wav.extend(b"RF64\xff\xff\xff\xffWAVEds64");
        wav.extend(28u32.to_le_bytes());
        wav.extend(0u64.to_le_bytes());
        wav.extend(size.to_le_bytes());
        wav.extend((size / u64::from(stride)).to_le_bytes());
        wav.extend(0u32.to_le_bytes());
    } else {
        wav.extend(b"RIFF\0\0\0\0WAVE");
    }
    let mut fmt = Vec::new();
    fmt.extend(if extended { 0xfffeu16 } else { tag }.to_le_bytes());
    fmt.extend(channels.to_le_bytes());
    fmt.extend(48000u32.to_le_bytes());
    fmt.extend((48000u32 * u32::from(stride)).to_le_bytes());
    fmt.extend(stride.to_le_bytes());
    fmt.extend((width * 8).to_le_bytes());
    if extended {
        fmt.extend(22u16.to_le_bytes());
        fmt.extend((width * 8).to_le_bytes());
        fmt.extend(0u32.to_le_bytes());
        fmt.extend(tag.to_le_bytes());
        fmt.extend([0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    }
    chunk(&mut wav, b"fmt ", &fmt);
    chunk(&mut wav, b"bext", &[0; 602]);
    chunk(&mut wav, b"JUNK", b"12345");
    wav.extend(b"data");
    wav.extend(if rf { u32::MAX } else { size as u32 }.to_le_bytes());
    let length = wav.len() as u64 + size + size % 2 - 8;
    if rf {
        wav[20..28].copy_from_slice(&length.to_le_bytes())
    } else {
        wav[4..8].copy_from_slice(&(length as u32).to_le_bytes())
    }
    wav
}
#[test]
fn padded_bwf_peaks_and_channel_order() {
    for rf in [true, false] {
        for ext in [true, false] {
            for (tag, n, encoding) in [
                (1, 2, Encoding::I16),
                (1, 3, Encoding::I24),
                (1, 4, Encoding::I32),
                (3, 4, Encoding::F32),
            ] {
                let mut bytes = header(tag, n, 3, ext, rf, u64::from(n) * 9);
                let mut expected = Vec::new();
                for val in [
                    i32::MIN,
                    i32::MAX,
                    -123456789,
                    0,
                    1,
                    -1,
                    65536,
                    -65536,
                    101010101,
                ] {
                    if tag == 1 {
                        let shift = 32 - n * 8;
                        bytes.extend(&(val.to_le_bytes())[(shift / 8) as usize..]);
                        expected.push((val >> shift) as f32 / (1u32 << (n * 8 - 1)) as f32);
                    } else {
                        let f = if val == 0 {
                            -0.0
                        } else {
                            val as f32 / 123456789.
                        };
                        bytes.extend(f.to_le_bytes());
                        expected.push(f);
                    }
                }
                if n == 3 {
                    bytes.push(0)
                }
                let mut wav = Cursor::new(bytes);
                let layout = WaveLayout::inspect(&mut wav).unwrap();
                assert_eq!(
                    (
                        layout.rate(),
                        layout.frames(),
                        layout.channels(),
                        layout.encoding()
                    ),
                    (48000, 3, 3, encoding)
                );
                for channel in [2, 0, 1] {
                    for (at, count) in [(2, 1), (0, 3), (1, 2), (3, 0)] {
                        let mut out = vec![42.; count];
                        let mut raw = vec![0; layout.scratch_bytes(count).unwrap()];
                        layout
                            .read_channel(&mut wav, channel, at, &mut out, &mut raw)
                            .unwrap();
                        for (i, sample) in out.iter().enumerate() {
                            assert_eq!(
                                sample.to_bits(),
                                expected[3 * (at as usize + i) + usize::from(channel)].to_bits()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn rf64_reads_beyond_the_riff_boundary_from_a_sparse_file() {
    let payload = (1u64 << 32) + 8;
    let mut file = tempfile::tempfile().unwrap();
    let h = header(1, 2, 2, true, true, payload);
    file.write_all(&h).unwrap();
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(h.len() as u64 + payload - 4))
        .unwrap();
    file.write_all(&[0, 64, 0, 128]).unwrap();
    let layout = WaveLayout::inspect(&mut file).unwrap();
    assert_eq!(layout.frames(), payload / 4);
    let mut out = [0.];
    for (ch, exp) in [(0, 0.5), (1, -1.)] {
        layout
            .read_channel(&mut file, ch, layout.frames() - 1, &mut out, &mut [0; 4])
            .unwrap();
        assert_eq!(out, [exp]);
    }
}

#[test]
fn invalid_inputs_never_publish_partial_samples() {
    let mut bytes = header(1, 2, 1, false, false, 4);
    bytes.extend([128, 255, 42, 0]);
    let mut wav = Cursor::new(bytes.clone());
    let layout = WaveLayout::inspect(&mut wav).unwrap();
    assert_eq!(layout.scratch_bytes(usize::MAX), None);
    let mut out = [7.; 2];
    for (channel, offset, len) in [(1, 0, 4), (0, 1, 4), (0, u64::MAX, 4), (0, 0, 3)] {
        assert!(
            layout
                .read_channel(&mut wav, channel, offset, &mut out, &mut [0; 4][..len])
                .is_err()
        );
    }
    wav.get_mut().pop();
    assert!(
        layout
            .read_channel(&mut wav, 0, 0, &mut out, &mut [0; 4])
            .is_err()
    );
    assert_eq!(out, [7.; 2]);
    for n in 0..bytes.len() {
        assert!(WaveLayout::inspect(&mut Cursor::new(&bytes[..n])).is_err());
    }
    chunk(&mut bytes, b"data", &[15, 16]);
    let length = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&length.to_le_bytes());
    assert!(WaveLayout::inspect(&mut Cursor::new(bytes)).is_err());
    for (tag, n) in [(2, 2), (3, 2), (1, 1), (1, 5)] {
        let mut bad = header(tag, n, 1, false, false, 6);
        bad.extend([0; 6]);
        assert!(WaveLayout::inspect(&mut Cursor::new(bad)).is_err());
    }
    let mut rf = header(1, 2, 2, true, true, 4);
    rf.extend([0; 4]);
    for i in [20, 28, 36, 44, 74, 83] {
        let mut bad = rf.clone();
        bad[i] = 0xf1;
        assert!(WaveLayout::inspect(&mut Cursor::new(bad)).is_err(), "{i}");
    }
}
