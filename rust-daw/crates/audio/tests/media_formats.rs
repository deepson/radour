// SPDX-License-Identifier: GPL-3.0-or-later
use daw_lab_audio::wave::{Encoding, WaveLayout};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

#[path = "support/realtime.rs"]
mod realtime;

fn aiff_size(file: &mut [u8]) {
    let len = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&len.to_be_bytes());
}

fn aiff_chunk(file: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    file.extend(id);
    file.extend((body.len() as u32).to_be_bytes());
    file.extend(body);
    if body.len() % 2 == 1 {
        file.push(0);
    }
    aiff_size(file);
}

fn aiff(code: Option<&[u8; 4]>, bits: u16, frames: u32, skip: u32, pcm: &[u8]) -> Vec<u8> {
    let mut file = b"FORM\0\0\0\0AIFF".to_vec();
    if code.is_some() {
        file[11] = b'C';
        aiff_chunk(&mut file, b"FVER", &0xa280_5140u32.to_be_bytes());
    }
    let mut common = 1u16.to_be_bytes().to_vec();
    common.extend(frames.to_be_bytes());
    common.extend(bits.to_be_bytes());
    common.extend([0x40, 0x0e, 0xbb, 0x80, 0, 0, 0, 0, 0, 0]); // 48000
    if let Some(tag) = code {
        common.extend(tag);
        common.extend(b"\x03pcm");
    }
    aiff_chunk(&mut file, b"COMM", &common);
    aiff_chunk(&mut file, b"NAME", b"odd");
    let mut sound = skip.to_be_bytes().to_vec();
    sound.extend([0; 4]);
    sound.resize(8 + skip as usize, 0xab);
    sound.extend(pcm);
    aiff_chunk(&mut file, b"SSND", &sound);
    file
}

fn caf_chunk(file: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    file.extend(id);
    file.extend((body.len() as i64).to_be_bytes());
    file.extend(body);
}

fn caf(flags: u32, bits: u32, channels: u32, pcm: &[u8]) -> Vec<u8> {
    let mut file = b"caff\0\x01\0\0".to_vec();
    let mut desc = 48000_f64.to_be_bytes().to_vec();
    desc.extend(b"lpcm");
    for n in [flags, channels * bits / 8, 1, channels, bits] {
        desc.extend(n.to_be_bytes());
    }
    caf_chunk(&mut file, b"desc", &desc);
    caf_chunk(&mut file, b"free", b"odd");
    let mut data = 7u32.to_be_bytes().to_vec(); // edit count
    data.extend(pcm);
    caf_chunk(&mut file, b"data", &data);
    file
}

const GUID: [u8; 12] = [243, 172, 211, 17, 140, 209, 0, 192, 79, 142, 219, 138];

fn wave64_size(file: &mut [u8]) {
    let size = file.len() as u64;
    file[16..24].copy_from_slice(&size.to_le_bytes());
}

fn wave64_chunk(file: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    file.resize(file.len().next_multiple_of(8), 0);
    file.extend(id);
    file.extend(GUID);
    file.extend((body.len() as u64 + 24).to_le_bytes());
    file.extend(body);
    wave64_size(file);
}

fn wave64(pcm: &[u8]) -> Vec<u8> {
    let mut file = b"riff".to_vec();
    file.extend([46, 145, 207, 17, 165, 214, 40, 219, 4, 193, 0, 0]);
    file.extend([0; 8]);
    file.extend(b"wave");
    file.extend(GUID);
    let mut fmt = 0xfffeu16.to_le_bytes().to_vec();
    fmt.extend(2u16.to_le_bytes());
    fmt.extend(48000u32.to_le_bytes());
    fmt.extend(192000u32.to_le_bytes());
    fmt.extend(4u16.to_le_bytes());
    fmt.extend(16u16.to_le_bytes());
    fmt.extend(22u16.to_le_bytes());
    fmt.extend(16u16.to_le_bytes());
    fmt.extend(3u32.to_le_bytes());
    fmt.extend([1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    wave64_chunk(&mut file, b"fmt ", &fmt);
    wave64_chunk(&mut file, b"junk", b"12345");
    wave64_chunk(&mut file, b"data", pcm);
    file
}

fn find(file: &[u8], id: &[u8; 4]) -> usize {
    file.windows(4).position(|bytes| bytes == id).unwrap()
}

fn reject(file: &[u8]) {
    assert!(
        WaveLayout::inspect(&mut Cursor::new(file)).is_err(),
        "accepted {file:02x?}"
    );
}

fn bad_field(file: &[u8], index: usize, value: &[u8]) {
    let mut bad = file.to_vec();
    bad[index..index + value.len()].copy_from_slice(value);
    reject(&bad);
}

fn check(file: &[u8], encoding: Encoding, channel: u16, expected: &[f32]) {
    let mut input = Cursor::new(file);
    let mut out = vec![42.; expected.len()];
    let mut scratch = vec![0; file.len()];
    let allocations = realtime::measure(|| {
        let layout = WaveLayout::inspect(&mut input).unwrap();
        assert_eq!(
            (layout.rate(), layout.frames(), layout.encoding()),
            (48000, expected.len() as u64, encoding)
        );
        layout
            .read_channel(&mut input, channel, 0, &mut out, &mut scratch)
            .unwrap();
        layout
            .read_channel(&mut input, channel, layout.frames(), &mut [], &mut [])
            .unwrap();
    });
    assert_eq!(allocations, 0);
    for (sample, reference) in out.iter().zip(expected) {
        assert_eq!(sample.to_bits(), reference.to_bits());
    }
}

#[test]
fn aiff_exact_rates_compression_names_offsets_and_padding() {
    // COMM at byte 12, 80-bit rate at 28.
    let mut file = aiff(None, 24, 1, 0, &[0x80, 0, 0]);
    check(&file, Encoding::I24, 0, &[-1.]);
    let sound = find(&file, b"SSND");
    file[sound + 4..sound + 8].copy_from_slice(&12u32.to_be_bytes());
    check(&file, Encoding::I24, 0, &[-1.]);
    bad_field(&file, file.len() - 1, &[1]);
    for (header, expected) in [
        ([0x40, 0x0b, 0xfa, 0x00], 8000),
        ([0x40, 0x11, 0xbb, 0x80], 384000),
    ] {
        file[28..32].copy_from_slice(&header);
        assert_eq!(
            WaveLayout::inspect(&mut Cursor::new(&file)).unwrap().rate(),
            expected
        );
    }
    for (code, bits, pcm, enc, target) in [
        (b"NONE", 16, &[0x40, 0][..], Encoding::I16, 0.5),
        (b"twos", 8, &[0x80], Encoding::I8, -1.),
        (b"raw ", 8, &[0], Encoding::U8, -1.),
        (b"sowt", 24, &[1, 0, 0], Encoding::I24, 1. / 8388608.),
        (b"fl32", 32, &(-0.0_f32).to_be_bytes(), Encoding::F32, -0.),
        (b"fl64", 64, &1.5_f64.to_be_bytes(), Encoding::F64, 1.5),
    ] {
        check(&aiff(Some(code), bits, 1, 3, pcm), enc, 0, &[target]);
    }
}

#[test]
fn aiff_rejects_bad_rate_size_offset_version_or_codec() {
    let file = aiff(None, 16, 2, 0, &[0; 4]);
    let sound = find(&file, b"SSND");
    bad_field(&file, 8, b"AIxx");
    bad_field(&file, 20, &[0, 0]); // no channels
    bad_field(&file, 22, &u32::MAX.to_be_bytes());
    bad_field(&file, 26, &20u16.to_be_bytes());
    bad_field(&file, 28, &[0xc0]); // negative rate
    bad_field(&file, 28, &[0x7f, 0xff]);
    bad_field(&file, 30, &[0x7f]); // missing explicit integer bit
    bad_field(&file, 37, &[1]); // fractional Hz too small to keep in f64
    bad_field(&file, sound + 8, &u32::MAX.to_be_bytes());
    bad_field(&file, sound + 12, &1u32.to_be_bytes());
    reject(&aiff(None, 8, 1, 0, &[1, 0])); // a whole extra frame is ambiguous
    reject(&aiff(None, 16, 0, 0, &[]));
    let mut file = aiff(Some(b"fl32"), 32, 1, 0, &[0; 4]);
    bad_field(&file, 20, &[0; 4]);
    bad_field(&file, 12, b"NAME");
    let code = find(&file, b"fl32");
    for tag in [b"FL64", b"ima4", b"in24", b"ulaw"] {
        bad_field(&file, code, tag);
    }
    bad_field(&file, code + 4, &[255]);
    aiff_chunk(&mut file, b"SSND", &[0; 12]);
    reject(&file);
}

#[test]
fn caf_lpcm_eof_length_packet_info_odd_metadata_and_64_channels() {
    let mut pcm = [0; 512];
    pcm[504..].copy_from_slice(&(-2.5_f64).to_le_bytes());
    let mut file = caf(3, 64, 64, &pcm);
    check(&file, Encoding::F64, 63, &[-2.5]);
    check(&file, Encoding::F64, 62, &[0.]);
    let data = find(&file, b"data");
    file[data + 4..data + 12].copy_from_slice(&(-1i64).to_be_bytes());
    check(&file, Encoding::F64, 63, &[-2.5]);
    let mut file = caf(0, 24, 1, &[0x7f, 0xff, 0xff]);
    let mut table = [0; 24];
    table[7] = 1;
    table[15] = 1;
    caf_chunk(&mut file, b"pakt", &table);
    check(&file, Encoding::I24, 0, &[8388607. / 8388608.]);
    let pakt = find(&file, b"pakt") + 12;
    for offset in [7, 15, 19, 23] {
        bad_field(&file, pakt + offset, &[2]);
    }
    caf_chunk(&mut file, b"pakt", &table);
    reject(&file);
    let mut file = caf(2, 8, 1, &[0xff]);
    file.push(0);
    check(&file, Encoding::I8, 0, &[-1. / 128.]);
    bad_field(&file, file.len() - 1, &[1]);
}

#[test]
fn caf_rejects_bad_flags_rate_packets_chunks_or_pcm() {
    let file = caf(0, 16, 1, &[0x40, 0]);
    bad_field(&file, 4, &[0, 2]);
    bad_field(&file, 7, &[1]);
    bad_field(&file, 8, b"free");
    bad_field(&file, 12, &33i64.to_be_bytes());
    for hz in [f64::NAN, f64::INFINITY, 7999., 48000.5, 384001., -48000.] {
        bad_field(&file, 20, &hz.to_be_bytes());
    }
    bad_field(&file, 28, b"alac");
    for (field, val) in [
        (32, 1u32),
        (32, 4),
        (36, 1),
        (40, 0),
        (40, 2),
        (44, 0),
        (44, 65),
        (44, 65537),
        (48, 12),
    ] {
        bad_field(&file, field, &val.to_be_bytes());
    }
    let data = find(&file, b"data");
    for len in [-2, 0, 3, 4, 5, 7, i64::MAX] {
        bad_field(&file, data + 4, &len.to_be_bytes());
    }
    bad_field(&file, 56, &(-1i64).to_be_bytes()); // indefinite length on 'free'
    reject(&caf(0, 16, 2, &[0; 2]));
    reject(&caf(0, 16, 2, &[]));
    for id in [b"desc", b"data", b"pakt"] {
        let mut bad = file.clone();
        caf_chunk(&mut bad, id, &[0; 6]);
        reject(&bad);
    }
}

#[test]
fn wave64_extensible_checks_full_guids_alignment_and_sample_count() {
    let mut file = wave64(&[0x00, 0x40, 0x00, 0x80]);
    check(&file, Encoding::I16, 1, &[-1.]);
    wave64_chunk(&mut file, b"fact", &1u64.to_le_bytes());
    check(&file, Encoding::I16, 0, &[0.5]);
    for offset in [
        4,
        27,
        39,
        44,
        55,
        find(&file, b"data") + 4,
        find(&file, b"fact") + 15,
    ] {
        bad_field(&file, offset, &[!file[offset]]);
    }
    bad_field(&file, 16, &u64::MAX.to_le_bytes());
    let fmt = find(&file, b"fmt ") + 24;
    for (offset, byte) in [
        (2, 0),
        (4, 1),
        (8, 1),
        (12, 3),
        (16, 0),
        (18, 15),
        (20, 1),
        (24, 17),
        (39, 0),
    ] {
        bad_field(&file, fmt + offset, &[byte]);
    }
    let data = find(&file, b"data");
    for length in [0u64, 23, 24, 27, 29, u64::MAX] {
        bad_field(&file, data + 16, &length.to_le_bytes());
    }
    bad_field(&file, find(&file, b"fact") + 24, &2u64.to_le_bytes());
    for id in [b"fmt ", b"data", b"fact", b"wavl"] {
        let mut bad = file.clone();
        wave64_chunk(&mut bad, id, &[0; 8]);
        reject(&bad);
    }
}

fn fixtures() -> [Vec<u8>; 3] {
    [
        aiff(Some(b"sowt"), 16, 2, 0, &[0; 4]),
        caf(1, 32, 1, &[0; 8]),
        wave64(&[0; 8]),
    ]
}

#[test]
fn truncation_or_invalid_ranges_never_publish_partial_audio() {
    for file in fixtures() {
        for len in 0..file.len() {
            reject(&file[..len]);
        }
        let mut reader = Cursor::new(file);
        let layout = WaveLayout::inspect(&mut reader).unwrap();
        assert_eq!(layout.scratch_bytes(usize::MAX), None);
        let mut out = [9.; 2];
        let mut scratch = vec![0; layout.scratch_bytes(2).unwrap()];
        for (ch, at, len) in [
            (layout.channels(), 0, scratch.len()),
            (0, u64::MAX, scratch.len()),
            (0, 1, scratch.len()),
            (0, 0, scratch.len() - 1),
        ] {
            assert!(
                layout
                    .read_channel(&mut reader, ch, at, &mut out, &mut scratch[..len])
                    .is_err()
            );
            assert_eq!(out, [9.; 2]);
        }
        reader.get_mut().pop();
        assert!(
            layout
                .read_channel(&mut reader, 0, 0, &mut out, &mut scratch)
                .is_err()
        );
        assert_eq!(out, [9.; 2]);
    }
}

#[test]
fn metadata_scans_have_a_fixed_upper_bound() {
    let [mut aiff, mut caf, mut w64] = fixtures();
    // Exactly 4096 chunks including metadata after the sound data.
    for _ in 4..4096 {
        aiff_chunk(&mut aiff, b"ANNO", &[]);
    }
    for _ in 3..4096 {
        caf_chunk(&mut caf, b"free", &[]);
        wave64_chunk(&mut w64, b"junk", &[]);
    }
    for file in [&aiff, &caf, &w64] {
        assert_eq!(
            WaveLayout::inspect(&mut Cursor::new(file))
                .unwrap()
                .frames(),
            2
        );
    }
    aiff_chunk(&mut aiff, b"ANNO", &[]);
    caf_chunk(&mut caf, b"free", &[]);
    wave64_chunk(&mut w64, b"junk", &[]);
    for file in [aiff, caf, w64] {
        assert!(WaveLayout::inspect(&mut Cursor::new(file)).is_err());
    }
}

struct Meter {
    file: std::fs::File,
    bytes: usize,
}

impl Read for Meter {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.bytes += n;
        Ok(n)
    }
}
impl Seek for Meter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

#[test]
fn caf_and_wave64_seek_over_sparse_metadata_and_pcm_beyond_four_gib() {
    let gap = (1u64 << 32) + 8;
    for is_caf in [true, false] {
        let mut header = if is_caf {
            caf(2, 16, 2, &[])
        } else {
            wave64(&[])
        };
        let metadata = if is_caf {
            find(&header, b"free")
        } else {
            find(&header, b"junk")
        };
        let mut audio = header.split_off(find(&header, b"data"));
        if is_caf {
            header.truncate(metadata + 12);
            header[metadata + 4..].copy_from_slice(&gap.to_be_bytes());
            audio[4..12].copy_from_slice(&(gap + 4).to_be_bytes());
        } else {
            header.truncate(metadata + 24);
            header[metadata + 16..].copy_from_slice(&(gap + 24).to_le_bytes());
            audio[16..24].copy_from_slice(&(gap + 24).to_le_bytes());
        }
        let data = header.len() as u64 + gap;
        let end = data + audio.len() as u64 + gap;
        if !is_caf {
            header[16..24].copy_from_slice(&end.to_le_bytes());
        }
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&header).unwrap();
        file.seek(SeekFrom::Start(data)).unwrap();
        file.write_all(&audio).unwrap();
        file.seek(SeekFrom::Start(end - 4)).unwrap();
        file.write_all(&[0, 0x40, 0, 0x80]).unwrap();
        let mut reader = Meter { file, bytes: 0 };
        let layout = WaveLayout::inspect(&mut reader).unwrap();
        assert_eq!(layout.frames(), gap / 4);
        let mut sample = [0.];
        layout
            .read_channel(
                &mut reader,
                1,
                layout.frames() - 1,
                &mut sample,
                &mut [0; 4],
            )
            .unwrap();
        assert_eq!(sample, [-1.]);
        assert!(reader.bytes < 256);
    }
}

#[test]
fn one_disk_playlist_can_map_three_containers_from_different_offsets() {
    use daw_lab_audio::region::{
        PreparedRegion, RegionControls,
        disk::{Channel, DiskPlaylist},
        playlist::{Placement, PreparedPlaylist},
    };
    let files = vec![
        Cursor::new(aiff(None, 16, 3, 0, &[0, 0, 0x40, 0, 0xc0, 0])),
        Cursor::new(caf(
            1,
            32,
            1,
            &[1.25_f32.to_be_bytes(), (-2.0_f32).to_be_bytes()].concat(),
        )),
        Cursor::new(wave64(&[0, 0, 0, 0x20, 0, 0x10, 0, 0xf0])),
    ];
    let region = PreparedRegion::new(RegionControls {
        length: 2,
        ticks_per_sample: 5880,
        scale: 1.,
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
        4,
    )
    .unwrap();
    let map = vec![vec![
        Channel {
            file: 0,
            channel: 0,
            offset: 1,
            gain: 1.,
        },
        Channel {
            file: 1,
            channel: 0,
            offset: 0,
            gain: 1.,
        },
        Channel {
            file: 2,
            channel: 1,
            offset: 0,
            gain: 1.,
        },
    ]];
    let mut disk = DiskPlaylist::new(plan, files, map, 48000, 3, 4).unwrap();
    let expected = [
        [0., 0.5, -0.5, 0.],
        [0., 1.25, -2., 0.],
        [0., 0.25, -0.125, 0.],
    ];
    for (channel, values) in expected.iter().enumerate() {
        let mut out = [9.; 4];
        disk.read(channel, 0, &mut out).unwrap();
        assert_eq!(&out, values);
    }
}

#[test]
fn interleaved_reads_require_complete_frames_and_preserve_output_on_error() {
    let mut input = Cursor::new(wave64(&[0, 0x10, 0, 0x20, 0, 0x40, 0, 0x80]));
    let layout = WaveLayout::inspect(&mut input).unwrap();
    let mut out = [9.; 4];
    let mut scratch = [0; 8];
    let count = realtime::measure(|| {
        layout
            .read_interleaved(&mut input, 0, &mut out, &mut scratch)
            .unwrap();
        layout
            .read_interleaved(&mut input, 2, &mut [], &mut [])
            .unwrap();
    });
    assert_eq!(count, 0);
    assert_eq!(out, [0.125, 0.25, 0.5, -1.]);
    out.fill(9.);
    for (at, n, bytes) in [(0, 3, 8), (1, 4, 8), (0, 4, 7), (u64::MAX, 0, 0)] {
        assert!(
            layout
                .read_interleaved(&mut input, at, &mut out[..n], &mut scratch[..bytes])
                .is_err()
        );
    }
    input.get_mut().pop();
    assert!(
        layout
            .read_interleaved(&mut input, 0, &mut out, &mut scratch)
            .is_err()
    );
    assert_eq!(out, [9.; 4]);
}
