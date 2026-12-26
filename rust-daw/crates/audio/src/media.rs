use super::{Pcm, amp};
use daw_lab_core::{Cue, Project};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub fn read(path: &Path) -> Result<(u32, Pcm)> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if !(1..=2).contains(&spec.channels)
        || !(8000..=96000).contains(&spec.sample_rate)
        || reader.duration() == 0
        || reader.duration() > 180 * spec.sample_rate
    {
        return Err("Для прототипа нужен WAV 1–2 канала, 8–96 кГц, до 180 секунд".into());
    }
    let ch = spec.channels as usize;
    let data: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let divisor = 2f32.powi(spec.bits_per_sample as i32 - 1);
            reader
                .samples::<i32>()
                .map(|r| r.map(|n| n as f32 / divisor))
                .collect::<std::result::Result<_, _>>()?
        }
    };
    if data.iter().any(|d| !d.is_finite() || d.abs() > 32.) {
        return Err("Некорректный диапазон WAV".into());
    }
    let mono = if ch == 1 {
        data
    } else {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|p| (p[0] + p[1]) * 0.5)
            .collect()
    };
    Ok((spec.sample_rate, Arc::from(mono)))
}
pub fn demo() -> (u32, Pcm, Vec<Cue>) {
    let rate = 48000;
    let mut data = vec![0.; 16 * 48000];
    let mut cues = vec![];
    for (i, (hz, label)) in [(65.41, "Cm"), (51.91, "A♭"), (77.78, "E♭"), (58.27, "B♭")]
        .into_iter()
        .cycle()
        .take(8)
        .enumerate()
    {
        let start = i * 96000;
        cues.push(Cue {
            start: start as u64,
            end: (start + 96000) as u64,
            text: format!("Такт {}    /    {}", i + 1, label),
        });
        for (f, s) in data[start..start + 96000].iter_mut().enumerate() {
            let t = (f % 24000) as f32 / 48000.;
            let a = std::f32::consts::TAU * hz * t;
            *s = 0.15
                * (a.sin() + 0.4 * (a * 2.).sin() + 0.14 * (a * 3.).sin())
                * (t * 120.).min(1.)
                * ((0.5 - t) * 25.).min(1.)
                * (-6. * t).exp();
        }
    }
    (rate, data.into(), cues)
}
pub fn write(path: &Path, pcm: &[f32], rate: u32, level: i16) -> Result<usize> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::new(BufWriter::new(File::create_new(path)?), spec)?;
    let a = amp(level as f32);
    let mut clipped = 0;
    for x in pcm {
        let y = x * a;
        clipped += usize::from(y.abs() > 1.);
        w.write_sample((y.clamp(-1., 1.) * 8388607.).round() as i32)?;
    }
    w.finalize()?;
    Ok(clipped)
}
pub fn save(path: &Path, p: &Project) -> Result<()> {
    let mut f = File::create_new(path)?;
    f.write_all(p.json().as_bytes())?;
    f.sync_all()?;
    Ok(())
}
