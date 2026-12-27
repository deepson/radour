// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic fixtures encoded by the local flac CLI, independent of Symphonia.
#![cfg(unix)]
use daw_lab_audio::wave::flac::{FlacReader, MAX_BLOCK_FRAMES};
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::process::Command;
use tempfile::tempfile;

fn sample(i: usize) -> i16 {
    (i as i32).wrapping_mul(0x7142_31b7).rotate_left(7) as i16
}

fn fixture(block: usize, frames: usize) -> File {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("signal.raw");
    let path = dir.path().join("signal.flac");
    let mut buffer = vec![0; 8192 * 4];
    let mut input = File::create(&raw).unwrap();
    for at in (0..frames).step_by(8192) {
        let n = 8192.min(frames - at);
        for (i, pair) in buffer[..n * 4]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            pair.copy_from_slice(&sample(at * 2 + i).to_le_bytes());
        }
        input.write_all(&buffer[..n * 4]).unwrap();
    }
    drop(input);
    let status = Command::new("flac")
        .args([
            "--silent",
            "--no-padding",
            "--no-seektable",
            "--force-raw-format",
            "--endian=little",
            "--sign=signed",
            "--channels=2",
            "--bps=16",
            "--sample-rate=44100",
            "--lax",
        ])
        .arg(format!("--blocksize={block}"))
        .arg("-o")
        .arg(&path)
        .arg(raw)
        .status()
        .unwrap();
    assert!(status.success());
    File::open(path).unwrap()
}

fn bytes(file: &File) -> Vec<u8> {
    let mut data = vec![0; file.metadata().unwrap().len() as usize];
    file.read_exact_at(&mut data, 0).unwrap();
    data
}

fn input(data: &[u8]) -> File {
    let mut file = tempfile().unwrap();
    file.write_all(data).unwrap();
    file
}

fn expected(i: usize) -> f32 {
    f32::from(sample(i)) / 32768.
}

#[test]
fn no_seektable_different_block_sizes_repeated_positions_and_independent_cursors() {
    fn send<T: Send>() {}
    send::<FlacReader>();
    for block in [192, 1024, 4096, 8192, 16384] {
        let frames = block * 5 + 13;
        let mut file = fixture(block, frames);
        file.seek(SeekFrom::Start(9)).unwrap();
        let mut a = FlacReader::open(&file).unwrap();
        let mut b = FlacReader::open(&file).unwrap();
        assert_eq!(a.frames(), frames as u64);
        assert_eq!(file.stream_position().unwrap(), 9);
        drop(file);
        for at in [
            frames - 1,
            0,
            block - 1,
            block,
            block + 1,
            2 * block,
            block,
            0,
            frames - 13,
            1,
            3 * block - 1,
        ] {
            let count = (frames - at).min(block * 2 + 3);
            let mut out = vec![0.; count * 2];
            a.read_interleaved(at as u64, &mut out)
                .unwrap_or_else(|e| panic!("block={block} at={at}: {e}"));
            for (i, s) in out.iter().enumerate() {
                assert_eq!(*s, expected(at * 2 + i), "block={block} at={at} sample={i}");
            }
            let start = frames - at - count;
            b.read_channel(1, start as u64, &mut out[..count]).unwrap();
            for (i, s) in out[..count].iter().enumerate() {
                assert_eq!(*s, expected((start + i) * 2 + 1));
            }
        }
    }
}

#[test]
fn invalid_requests_leave_output_and_position_usable() {
    let file = fixture(4096, MAX_BLOCK_FRAMES + 1);
    let mut reader = FlacReader::open(&file).unwrap();
    let mut out = vec![123.; MAX_BLOCK_FRAMES + 1];
    let end = reader.frames();
    reader.read_interleaved(end, &mut []).unwrap();
    assert!(reader.read_interleaved(end + 1, &mut []).is_err());
    assert!(reader.read_interleaved(u64::MAX, &mut out[..2]).is_err());
    assert!(reader.read_interleaved(0, &mut out[..3]).is_err());
    assert!(reader.read_channel(2, 0, &mut out[..2]).is_err());
    assert!(reader.read_channel(0, 0, &mut out).is_err());
    assert!(reader.read_channel(1, end - 1, &mut out[..2]).is_err());
    assert!(out.iter().all(|x| *x == 123.));
    reader
        .read_channel(1, 1, &mut out[..MAX_BLOCK_FRAMES])
        .unwrap();
    for (i, s) in out[..MAX_BLOCK_FRAMES].iter().enumerate() {
        assert_eq!(*s, expected((i + 1) * 2 + 1));
    }
}

#[test]
fn malformed_headers_unknown_or_inaccurate_length_and_truncated_streams() {
    let frames = 8192;
    let original = bytes(&fixture(1024, frames));
    for len in [0, 4, 40, 42, 45, original.len() / 2, original.len() - 1] {
        assert!(
            FlacReader::open(&input(&original[..len])).is_err(),
            "len={len}"
        );
    }
    for (i, value) in [(0, 0), (4, 1), (7, 33), (42, 0), (42, 255), (43, 255)] {
        let mut data = original.clone();
        data[i] = value;
        assert!(FlacReader::open(&input(&data)).is_err(), "index={i}");
    }
    for bits in [8, 12, 20, 32] {
        let mut data = original.clone();
        let code = bits - 1;
        data[20] = (data[20] & 0xfe) | (code >> 4);
        data[21] = (data[21] & 0x0f) | (code << 4);
        assert!(FlacReader::open(&input(&data)).is_err(), "bits={bits}");
    }
    let mut gap = original.clone();
    gap[4] = 128; // Pretend the following comment is audio.
    assert!(FlacReader::open(&input(&gap)).is_err());
    for declared in [0, 1, 1024, 7168, 8191, 8193, u32::MAX] {
        let mut data = original.clone();
        data[22..26].copy_from_slice(&declared.to_be_bytes());
        assert!(
            FlacReader::open(&input(&data)).is_err(),
            "declared={declared}"
        );
    }
}

#[test]
fn damaged_packet_does_not_skip_audio_or_deliver_partial_output() {
    let frames = 32768;
    let mut data = bytes(&fixture(1024, frames));
    let middle = data.len() / 2;
    data[middle] ^= 0x40;
    let mut reader = FlacReader::open(&input(&data)).unwrap();
    let mut out = vec![123.; frames * 2];
    assert!(reader.read_interleaved(0, &mut out).is_err());
    assert!(out.iter().all(|x| *x == 123.));
    reader.read_channel(1, 0, &mut out[..32]).unwrap();
    for (i, s) in out[..32].iter().enumerate() {
        assert_eq!(*s, expected(i * 2 + 1));
    }
}

#[test]
fn skip_large_sparse_ancillary_blocks_but_cap_their_number() {
    let encoded = bytes(&fixture(1024, 8192));
    let mut file = input(&encoded[..42]);
    for _ in 0..128 {
        file.write_all(&[6, 255, 255, 255]).unwrap();
        file.seek(SeekFrom::Current(0xffffff)).unwrap();
    }
    file.write_all(&encoded[42..]).unwrap();
    let mut reader = FlacReader::open(&file).unwrap();
    let mut out = [0.; 32];
    reader.read_channel(0, 123, &mut out).unwrap();
    assert_eq!(out[0], expected(123 * 2));
    let mut capped = input(&encoded[..42]);
    for _ in 0..4096 {
        capped.write_all(&[1, 0, 0, 0]).unwrap();
    }
    capped.write_all(&encoded[42..]).unwrap();
    assert!(FlacReader::open(&capped).is_err());
}

#[test]
#[ignore = "wall time, run alone with --release --ignored --nocapture"]
fn flac_worker_cost() {
    use std::time::Instant;
    let frames = 44100 * 60;
    let file = fixture(4096, frames);
    let start = Instant::now();
    let mut reader = FlacReader::open(&file).unwrap();
    let open = start.elapsed();
    let mut pcm = [0.; 512];
    let start = Instant::now();
    for at in (0..frames).step_by(256) {
        let n = 256.min(frames - at);
        reader
            .read_interleaved(at as u64, &mut pcm[..2 * n])
            .unwrap();
        assert_eq!(pcm[2 * n - 1], expected(2 * (at + n) - 1));
    }
    let stream = start.elapsed();
    let start = Instant::now();
    let mut random = 17u32;
    for _ in 0..500 {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        let at = random as usize % (frames - pcm.len());
        reader.read_channel(1, at as u64, &mut pcm).unwrap();
        assert_eq!(pcm[0], expected(2 * at + 1));
        assert_eq!(pcm[511], expected(2 * (at + 511) + 1));
    }
    let seek = start.elapsed();
    eprintln!(
        "FLAC {} bytes, 60s stereo 44.1 kHz 16-bit. Open {open:?}, 256-frame reads {stream:?} ({:.1}x), 500 random 512-frame channel reads {seek:?}, mean {:?}",
        file.metadata().unwrap().len(),
        60. / stream.as_secs_f64(),
        seek / 500
    );
}
