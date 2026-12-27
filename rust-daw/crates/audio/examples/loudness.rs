// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only example for a mono or stereo file accepted by WaveLayout.
use daw_lab_audio::{
    loudness::{LoudnessMeter, LoudnessReport},
    wave::WaveLayout,
};
use std::error::Error;
use std::fs::File;
use std::io::{Read, Seek};

fn measure(mut input: impl Read + Seek) -> Result<LoudnessReport, Box<dyn Error>> {
    let source = WaveLayout::inspect(&mut input)?;
    let mut meter = LoudnessMeter::new(source.rate(), source.channels())?;
    const BLOCK: usize = 4096;
    let mut scratch = vec![0; source.scratch_bytes(BLOCK).ok_or("invalid block size")?];
    let mut buffers = vec![[0.0; BLOCK]; usize::from(source.channels())];
    let mut at = 0;
    while at < source.frames() {
        let n = (source.frames() - at).min(BLOCK as u64) as usize;
        for (c, buffer) in buffers.iter_mut().enumerate() {
            source.read_channel(&mut input, c as u16, at, &mut buffer[..n], &mut scratch)?;
        }
        if buffers.len() == 1 {
            meter.push_interleaved(&buffers[0][..n])?;
        } else {
            meter.push_planar(&[&buffers[0][..n], &buffers[1][..n]])?;
        }
        at += n as u64;
    }
    Ok(meter.finish())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage = "loudness FILE.wav";
    let path = args.next().ok_or(usage)?;
    if args.next().is_some() {
        return Err(usage.into());
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&measure(File::open(path)?)?)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn exact_last_frame_on_both_channels() {
        let mut file = Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut file, spec).unwrap();
        for _ in 0..4096 {
            writer.write_sample(8192_i16).unwrap();
            writer.write_sample(0_i16).unwrap();
        }
        writer.write_sample(8192_i16).unwrap();
        writer.write_sample(i16::MIN).unwrap();
        writer.finalize().unwrap();
        let report = measure(file).unwrap();
        assert_eq!(report.frames, 4097);
        assert_eq!(report.channels, 2);
        assert_eq!(report.sample_peak_dbfs, Some(0.0));
        assert_eq!(report.integrated_lufs, None);
    }
}
