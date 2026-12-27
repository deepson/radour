// SPDX-License-Identifier: GPL-3.0-or-later
#![cfg(unix)]
use daw_lab_audio::library::{Library, Query};
use daw_lab_audio::wave::WaveLayout;
use hound::{SampleFormat, WavSpec, WavWriter};
use std::fs;
use std::io::Cursor;

fn stereo_16(bytes: u32) -> Vec<u8> {
    let mut wav =
        b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data"
            .to_vec();
    let padded = bytes.next_multiple_of(2);
    wav[4..8].copy_from_slice(&(36 + padded).to_le_bytes());
    wav.extend(bytes.to_le_bytes());
    wav.resize(44 + padded as usize, 0);
    wav
}

#[test]
fn catalog_rejects_an_incomplete_pcm_frame_instead_of_rounding_down() {
    let tmp = tempfile::tempdir().unwrap();
    let bank = tmp.path().join("bank");
    fs::create_dir(&bank).unwrap();
    for size in 4..8 {
        fs::write(bank.join(format!("{size}.wav")), stereo_16(size)).unwrap();
    }
    let mut lib = Library::open(&tmp.path().join("index")).unwrap();
    let job = lib.start_scan(vec![bank]).unwrap();
    let report = lib.apply(job).unwrap();
    assert_eq!(report.failed, 3, "{report:?}");
    assert_eq!(report.indexed, 1, "{report:?}");
}

fn mono(bits: u16, frames: usize) -> Vec<u8> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: if bits == 8 { 4000 } else { 48000 },
        bits_per_sample: bits,
        sample_format: SampleFormat::Int,
    };
    let mut wav = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(&mut wav, spec).unwrap();
    for i in 0..frames {
        writer.write_sample(sample(i)).unwrap();
    }
    writer.finalize().unwrap();
    wav.into_inner()
}

fn sample(i: usize) -> i32 {
    (i * 13 % 255) as i32 - 127
}

#[test]
fn complete_odd_sized_mono_data_survives_with_or_without_final_pad() {
    let tmp = tempfile::tempdir().unwrap();
    let bank = tmp.path().join("bank");
    fs::create_dir(&bank).unwrap();
    // Keep catalog support for unsigned 8-bit and sub-8 kHz, outside WaveLayout.
    fs::write(bank.join("unsigned.wav"), mono(8, 3)).unwrap();
    for frames in [1, 3, 511, 1151, 1153, 4097] {
        let wav = mono(24, frames);
        assert_eq!(wav.len() % 2, 1);
        for pad in [false, true] {
            let mut data = wav.clone();
            if pad {
                data.push(0);
                let size = (data.len() - 8) as u32;
                data[4..8].copy_from_slice(&size.to_le_bytes());
            }
            fs::write(bank.join(format!("{frames}-{pad}.wav")), &data).unwrap();
            let mut input = Cursor::new(data);
            let layout = WaveLayout::inspect(&mut input).unwrap();
            assert_eq!(layout.frames(), frames as u64);
            for at in [frames - 1, 0, frames / 2, frames] {
                let mut out = vec![1.; (frames - at).min(37)];
                let mut scratch = vec![0; layout.scratch_bytes(out.len()).unwrap()];
                layout
                    .read_interleaved(&mut input, at as u64, &mut out, &mut scratch)
                    .unwrap();
                for (i, &x) in out.iter().enumerate() {
                    assert_eq!(x, sample(at + i) as f32 / 8388608.);
                }
            }
            // Removing a pad or a sample without updating the header is truncation.
            input.get_mut().pop();
            assert!(WaveLayout::inspect(&mut input).is_err());
        }
    }
    let mut lib = Library::open(&tmp.path().join("index")).unwrap();
    let job = lib.start_scan(vec![bank]).unwrap();
    let report = lib.apply(job).unwrap();
    assert_eq!(report.failed, 0, "{report:?}");
    assert_eq!(report.indexed, 13);
    for hit in lib.search(Query::default()) {
        let at = hit.metadata.frames - 1;
        let pcm = lib.preview(hit.path, hit.id, at, 2, -12.).unwrap();
        let scale = if hit.metadata.bits == Some(8) {
            128.
        } else {
            8388608.
        };
        assert_eq!(
            pcm.interleaved,
            [sample(at as usize) as f32 / scale * daw_lab_audio::amp(-12.)]
        );
    }
}

#[test]
fn short_reads_and_shared_scratch_do_not_mix_pcm_sources() {
    use std::io::{self, Read, Seek, SeekFrom};

    struct Pieces(Cursor<Vec<u8>>);
    impl Read for Pieces {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            // Even the shortest whole stereo frame requires more than one read.
            let n = 3.min(data.len());
            self.0.read(&mut data[..n])
        }
    }
    impl Seek for Pieces {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.0.seek(pos)
        }
    }

    fn source(sign: i16) -> Pieces {
        let mut data = stereo_16(4097 * 4);
        for (i, dst) in data[44..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            dst.copy_from_slice(&(sign * (i as i16 + 1)).to_le_bytes());
        }
        Pieces(Cursor::new(data))
    }

    let mut left = source(-1);
    let mut right = source(1);
    let a = WaveLayout::inspect(&mut left).unwrap();
    let b = WaveLayout::inspect(&mut right).unwrap();
    let mut scratch = vec![0; a.scratch_bytes(31).unwrap()];
    let mut pcm = [0.; 62];
    for at in [4096, 0, 1151, 1152, 1151, 17, 4066, 1, 4095] {
        let n = 31.min(4097 - at);
        for (layout, file, sign) in [(a, &mut left, -1.), (b, &mut right, 1.)] {
            layout
                .read_interleaved(file, at as u64, &mut pcm[..2 * n], &mut scratch)
                .unwrap();
            for (i, &x) in pcm[..2 * n].iter().enumerate() {
                assert_eq!(x, sign * (at * 2 + i + 1) as f32 / 32768.);
            }
        }
    }
    left.0.get_mut().pop();
    pcm.fill(17.);
    assert!(
        a.read_channel(&mut left, 1, 4066, &mut pcm[..31], &mut scratch)
            .is_err()
    );
    assert_eq!(pcm, [17.; 62]);
    b.read_channel(&mut right, 1, 4096, &mut pcm[..1], &mut scratch)
        .unwrap();
    assert_eq!(pcm[0], 8194. / 32768.);
}
