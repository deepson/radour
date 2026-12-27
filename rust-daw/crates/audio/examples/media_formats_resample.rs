// SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic 44.1 kHz stereo PCM24 -> 48 kHz Float32 WAV with independent
//! hound read-back. Files live only inside the example's temporary directory.
use daw_lab_audio::wave::{
    WaveLayout,
    resample::{Quality, Resampler, output_frames},
};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use std::error::Error;
use std::f64::consts::TAU;
use std::fs::File;
use std::io;
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const SRC: u32 = 44100;
const DST: u32 = 48000;

fn tones(i: usize, rate: u32) -> [f64; 2] {
    let t = TAU * i as f64 / f64::from(rate);
    [0.71 * (997. * t).sin(), 0.29 * (3001. * t + 0.35).sin()]
}

fn synthetic(path: &Path, n: usize) -> Result<()> {
    let spec = WavSpec {
        channels: 2,
        sample_rate: SRC,
        bits_per_sample: 24,
        sample_format: SampleFormat::Int,
    };
    let mut wav = WavWriter::create(path, spec)?;
    for i in 0..n {
        for x in tones(i, SRC) {
            wav.write_sample((x * 8388608.).round() as i32)?;
        }
    }
    wav.finalize()?;
    Ok(())
}

fn convert(source: &Path, destination: &Path, quality: Quality, block: usize) -> Result<u64> {
    let mut input = File::open(source)?;
    let layout = WaveLayout::inspect(&mut input)?;
    let mut src = Resampler::new(layout.rate(), DST, layout.channels(), quality)?;
    let channels = usize::from(layout.channels());
    let mut samples = vec![0.; block * channels];
    let mut scratch = vec![0; layout.scratch_bytes(block).unwrap()];
    let spec = WavSpec {
        channels: layout.channels(),
        sample_rate: DST,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    let mut output = WavWriter::create(destination, spec)?;
    let mut write = |buffer: &[f32]| -> io::Result<()> {
        for &sample in buffer {
            output.write_sample(sample).map_err(io::Error::other)?;
        }
        Ok(())
    };
    let mut at = 0;
    while at < layout.frames() {
        let n = (layout.frames() - at).min(block as u64) as usize;
        let pcm = &mut samples[..n * channels];
        layout.read_interleaved(&mut input, at, pcm, &mut scratch)?;
        src.process(pcm, &mut write)?;
        at += n as u64;
    }
    let count = src.finish(write)?;
    output.finalize()?;
    Ok(count)
}

fn verify(path: &Path, n: u64) -> Result<()> {
    let wav = WavReader::open(path)?;
    assert_eq!(u64::from(wav.duration()), n);
    assert_eq!(
        wav.spec(),
        WavSpec {
            channels: 2,
            sample_rate: DST,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float
        }
    );
    let mut samples = wav.into_samples::<f32>();
    let mut energy = [0.; 2];
    for i in 0..n as usize {
        for (ch, ideal) in tones(i, DST).into_iter().enumerate() {
            let actual = samples.next().unwrap()?;
            assert!(actual.is_finite());
            if (512..n as usize - 512).contains(&i) {
                energy[ch] += (f64::from(actual) - ideal).powi(2);
            }
        }
    }
    assert!(samples.next().is_none());
    let rms = energy.map(|sum| (sum / (n - 1024) as f64).sqrt());
    println!(
        "WAV 44100 -> 48000 Hz, {n} stereo frames, RMS error L {:.3e} R {:.3e}",
        rms[0], rms[1]
    );
    assert!(rms.iter().all(|&e| e < 0.0001));
    Ok(())
}

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input.wav");
    let output = dir.path().join("converted.wav");
    let frames = 44117;
    synthetic(&input, frames)?;
    let n = convert(&input, &output, Quality::High, 113)?;
    assert_eq!(n, output_frames(frames as u64, SRC, DST)?);
    verify(&output, n)
}

#[test]
fn round_trip() {
    main().unwrap();
}

#[test]
#[ignore = "release throughput check, run separately on an idle machine"]
fn long_stereo_wav() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("long.wav");
    let output = dir.path().join("converted.wav");
    let seconds = 120;
    synthetic(&input, seconds * SRC as usize)?;
    for quality in [Quality::Standard, Quality::High] {
        let start = std::time::Instant::now();
        let n = convert(&input, &output, quality, 4096)?;
        let elapsed = start.elapsed().as_secs_f64();
        println!(
            "{quality:?}: {seconds} s PCM24 WAV -> Float32 WAV in {elapsed:.3} s ({:.2}x realtime)",
            seconds as f64 / elapsed
        );
        assert_eq!(n, seconds as u64 * u64::from(DST));
        verify(&output, n)?;
    }
    Ok(())
}
