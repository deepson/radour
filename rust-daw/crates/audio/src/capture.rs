// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in mono take and device-independent multichannel `takes` on Unix.
//! A preallocated SPSC queue isolates the input callback from file I/O.
//! Never append an incomplete recording to a session.
mod guide;
mod peaks;
#[cfg(all(unix, target_has_atomic = "64"))]
pub mod takes;
use crate::{device, media::Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
pub use guide::Guide;
use peaks::Peaks;
pub use peaks::peak_step;
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicU32, AtomicUsize,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Status {
    guide: Option<guide::Alignment>,
    frames: AtomicUsize,
    peak: AtomicU32,
    stalled: AtomicBool,
    error: AtomicBool,
    full: AtomicBool,
}

fn valid_sample(x: f32) -> bool {
    x.is_finite() && x.abs() <= 32.
}

fn receive(queue: &mut Producer<f32>, s: &Status, limit: usize, buf: &[f32]) {
    if s.error.load(Acquire) || s.full.load(Acquire) {
        return;
    }
    let start = s.frames.load(Acquire);
    let len = buf.len().min(limit - start);
    // A driver can prime with empty buffers before its first sample.
    // Once capture has started, an empty callback breaks continuity.
    if len == 0 && start == 0 {
        return;
    }
    if len == 0
        || buf[..len].iter().any(|&v| !valid_sample(v))
        || queue.push_entire_slice(&buf[..len]).is_err()
    {
        s.error.store(true, Release);
        return;
    }
    let peak = buf[..len].iter().fold(0f32, |peak, x| peak.max(x.abs()));
    s.peak.store(peak.to_bits(), Release);
    s.frames.store(start + len, Release);
    if start + len == limit {
        s.full.store(true, Release)
    }
}

fn write(
    mut queue: Consumer<f32>,
    mut file: File,
    path: &Path,
    rate: u32,
    peaks: &Peaks,
) -> Result<usize> {
    use crate::wave::{Encoding, WaveLayout};
    const BLOCK: usize = 4096;
    #[cfg(unix)]
    let mut digest = blake3::Hasher::new();
    #[cfg(unix)]
    let mut encoded = [[0u8; 4]; BLOCK];
    let mut wav = hound::WavWriter::new(
        BufWriter::new(&mut file),
        hound::WavSpec {
            sample_rate: rate,
            channels: 1,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    let mut n = 0;
    let mut flushed = 0;
    loop {
        let ended = queue.is_abandoned();
        let available = queue.slots().min(BLOCK);
        if available == 0 {
            if ended {
                break;
            }
            thread::sleep(Duration::from_millis(4));
            continue;
        }
        let chunk = queue.read_chunk(available)?;
        let (a, b) = chunk.as_slices();
        peaks.add(n, a);
        peaks.add(n + a.len(), b);
        #[cfg(unix)]
        {
            // Hash the input in bounded batches on this disk worker.
            let bytes = &mut encoded[..available];
            for (dst, sample) in bytes.iter_mut().zip(a.iter().chain(b)) {
                *dst = sample.to_le_bytes();
            }
            digest.update(bytes.as_flattened());
        }
        for v in chunk {
            wav.write_sample(v)?;
        }
        n += available;
        if n - flushed >= rate as usize {
            wav.flush()?;
            flushed = n
        }
    }
    wav.finalize()?;
    file.sync_all()?;
    if n == 0 {
        return Ok(0); // finish_take reports an empty source separately.
    }
    let layout = WaveLayout::inspect(&mut file)?;
    if layout.rate() != rate
        || layout.channels() != 1
        || layout.encoding() != Encoding::F32
        || layout.frames() != n as u64
    {
        return Err("Не совпадают параметры записанного WAV".into());
    }
    #[cfg(unix)]
    {
        use std::{
            io::{Read, Seek},
            os::unix::fs::MetadataExt,
        };
        // This hound writer places data last. Its unbuffered reader stops
        // at the first sample. Read at most one byte past the expected end.
        file.rewind()?;
        let pcm = hound::WavReader::new(&mut file)?.into_inner();
        let mut stored = blake3::Hasher::new();
        stored.update_reader(pcm.take(n as u64 * 4 + 1))?;
        if stored.finalize() != digest.finalize() {
            return Err("Проверка звука после записи WAV не прошла".into());
        }
        let original = file.metadata()?;
        let current = path.symlink_metadata()?;
        if original.dev() != current.dev() || original.ino() != current.ino() {
            return Err("Файл WAV заменён во время записи".into());
        }
    }
    #[cfg(not(unix))]
    if !path.symlink_metadata()?.is_file() {
        return Err("Файл WAV недоступен после записи".into());
    }
    Ok(n)
}

pub struct Capture {
    stream: cpal::Stream,
    output: Option<cpal::Stream>,
    last_played: (usize, Instant),
    last: (usize, Instant),
    status: Arc<Status>,
    peaks: Arc<Peaks>,
    writer: JoinHandle<Result<usize>>,
}
impl Capture {
    /// Call only from an explicit local record action and use a new file.
    pub fn start(backend: &str, rate: u32, path: &Path) -> Result<Self> {
        Self::open(backend, rate, path, None)
    }
    /// The backing mix is immutable. No part of the input is sent to the output.
    pub fn overdub(rate: u32, path: &Path, guide: Guide) -> Result<Self> {
        Self::open("pipewire", rate, path, Some(guide))
    }
    fn open(backend: &str, rate: u32, path: &Path, guide: Option<Guide>) -> Result<Self> {
        if !(8000..=96000).contains(&rate) {
            return Err("Для входа нужна частота 8–96 кГц".into());
        }
        let alignment = guide
            .as_ref()
            .map(|g| guide::Alignment::new(g, rate))
            .transpose()?;
        let host = device::host(backend)?;
        let input = host
            .default_input_device()
            .ok_or("Нет входного устройства")?;
        let (mut tx, rx) = RingBuffer::new(rate as usize * 2);
        let status = Arc::new(Status {
            guide: alignment,
            ..Default::default()
        });
        let output = if let Some(g) = guide {
            let device = host
                .default_output_device()
                .ok_or("Нет выхода для фонограммы")?;
            Some(guide::open(device, g, rate, status.clone())?)
        } else {
            None
        };
        let mut cycle = guide::Cycle::default();
        let (data, errors) = (status.clone(), status.clone());
        let config = cpal::StreamConfig {
            channels: 1,
            sample_rate: rate,
            buffer_size: cpal::BufferSize::Default,
        };
        let stream = input.build_input_stream(
            config,
            move |buf: &[f32], info| {
                if !data.full.load(Acquire)
                    && let Some(sync) = &data.guide
                {
                    let t = info.timestamp();
                    sync.input(
                        &mut cycle,
                        data.frames.load(Acquire),
                        buf.len(),
                        t.callback.as_nanos() as u64,
                        t.capture.as_nanos() as u64,
                    );
                }
                receive(&mut tx, &data, rate as usize * 180, buf)
            },
            move |_| errors.error.store(true, Release),
            None,
        )?;
        let file = File::create_new(path)?;
        let path = path.to_owned();
        let peaks = Arc::new(Peaks::new(rate));
        let meter = peaks.clone();
        let writer = thread::Builder::new()
            .name("take-wav".into())
            .spawn(move || write(rx, file, &path, rate, &meter))?;
        if let Some(guide) = &output {
            guide.play()?;
        }
        stream.play()?;
        Ok(Self {
            stream,
            output,
            last_played: (0, Instant::now()),
            last: (0, Instant::now()),
            status,
            peaks,
            writer,
        })
    }
    pub fn frames(&self) -> usize {
        self.status.frames.load(Acquire)
    }
    /// Number of frames in the region if stopped now (excluding warmup).
    pub fn take_frames(&self) -> usize {
        let Some(g) = &self.status.guide else {
            return self.frames();
        };
        let trim = g.trim.load(Acquire);
        if trim == 0 {
            0
        } else {
            self.frames().saturating_sub(trim)
        }
    }
    pub fn guide_playing(&self) -> bool {
        self.status
            .guide
            .as_ref()
            .is_some_and(|g| g.played.load(Acquire) > 0 && !g.done())
    }
    pub fn peak_hold(&self) -> f32 {
        self.peaks.highest()
    }
    /// Read the aligned input envelope from the UI thread.
    pub fn input_peaks(&self, start: usize, count: usize) -> Vec<f32> {
        let trim = if let Some(g) = &self.status.guide {
            let value = g.trim.load(Acquire);
            if value == 0 {
                return vec![];
            }
            value
        } else {
            0
        };
        self.peaks.read(start.saturating_add(trim), count)
    }
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.status.peak.load(Acquire))
    }
    /// Called by the UI timer. A device can enter Running but deliver no buffers.
    pub fn ended(&mut self) -> bool {
        let n = self.frames();
        if self.last.0 != n {
            self.last = (n, Instant::now())
        } else if self.last.1.elapsed() >= Duration::from_secs(3) {
            self.status.stalled.store(true, Release);
            return true;
        }
        if let Some(sync) = &self.status.guide {
            let frames = sync.played.load(Acquire);
            if frames != self.last_played.0 {
                self.last_played = (frames, Instant::now());
            } else if !sync.done() && self.last_played.1.elapsed() >= Duration::from_secs(3) {
                sync.fault.store(true, Release);
            }
            if sync.fault.load(Acquire) {
                return true;
            }
        }
        self.writer.is_finished()
            || self.status.full.load(Acquire)
            || self.status.error.load(Acquire)
    }
    /// Latch Stop at the UI boundary, before moving teardown and disk I/O
    /// to the worker. At most an already executing input block may finish.
    pub fn request_stop(&self) {
        self.status.full.store(true, Release);
    }
    pub fn finish(self) -> Result<usize> {
        self.finish_take().map(|(raw, _)| raw)
    }
    /// Return raw file length and leading frames to omit on import.
    pub fn finish_take(self) -> Result<(usize, usize)> {
        self.request_stop();
        drop(self.output);
        drop(self.stream);
        let frames = self.writer.join().map_err(|_| "Сбой записи на диск")??;
        if self.status.stalled.load(Acquire) || frames == 0 {
            return Err(
                "Вход не передаёт отсчёты. Проверьте соединение и частоту устройства".into(),
            );
        }
        if self.status.error.load(Acquire) || self.status.frames.load(Acquire) != frames {
            return Err("Обрыв входа, пропуск или пустой дубль. Проверьте WAV".into());
        }
        let trim = if let Some(sync) = &self.status.guide {
            if sync.fault.load(Acquire) {
                return Err("Пропуск, смена буфера или сбой синхронизации фонограммы".into());
            }
            let n = sync.trim.load(Acquire);
            if n == 0 || n >= frames {
                return Err("Остановлено до начала синхронного дубля".into());
            }
            n
        } else {
            0
        };
        Ok((frames, trim))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn immediate_stop_writes_partial_final_block_and_keeps_float_bits() {
        let (mut tx, rx) = RingBuffer::new(8);
        let status = Status::default();
        receive(&mut tx, &status, 5, &[0., -0.1234, 0.5]);
        receive(&mut tx, &status, 5, &[0.71, 1., 2., 3.]);
        assert!(status.full.load(Acquire));
        drop(tx);
        let out = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(
            write(
                rx,
                out.reopen().unwrap(),
                out.path(),
                48000,
                &Peaks::new(48000)
            )
            .unwrap(),
            5
        );
        let mut wav = hound::WavReader::open(out.path()).unwrap();
        assert_eq!(
            wav.samples::<f32>()
                .collect::<hound::Result<Vec<_>>>()
                .unwrap(),
            vec![0., -0.1234, 0.5, 0.71, 1.]
        );
    }

    #[cfg(unix)]
    #[test]
    fn mono_writer_never_confirms_damage_after_a_periodic_header_flush() {
        use std::{fs, os::unix::fs::FileExt};
        const COUNT: usize = 8192;
        #[derive(Debug, PartialEq)]
        enum Case {
            Intact,
            Changed,
            Truncated,
            Replaced,
            Header,
        }
        let mut accepted = Vec::new();
        for case in [
            Case::Intact,
            Case::Changed,
            Case::Truncated,
            Case::Replaced,
            Case::Header,
        ] {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("input.wav");
            let writer = File::create_new(&path).unwrap();
            let (mut tx, rx) = RingBuffer::new(COUNT);
            let status = Status::default();
            receive(&mut tx, &status, COUNT + 1, &[0.5; COUNT]);
            let name = path.clone();
            let worker = thread::spawn(move || write(rx, writer, &name, 8000, &Peaks::new(8000)));
            let limit = Instant::now() + Duration::from_secs(5);
            // Keep the producer alive while the writer exposes the periodic header.
            while !hound::WavReader::open(&path).is_ok_and(|w| w.duration() as usize == COUNT) {
                assert!(Instant::now() < limit);
                thread::sleep(Duration::from_millis(1));
            }
            let target = File::options().write(true).open(&path).unwrap();
            let length = target.metadata().unwrap().len();
            match case {
                Case::Intact => (),
                Case::Changed => target
                    .write_all_at(&(-0.25f32).to_le_bytes(), length - 4)
                    .unwrap(),
                Case::Truncated => target.set_len(length - 1).unwrap(),
                Case::Replaced => {
                    let old = temp.path().join("old.wav");
                    fs::rename(&path, &old).unwrap();
                    fs::copy(&old, &path).unwrap();
                }
                Case::Header => target.write_all_at(b"JUNK", 8).unwrap(),
            }
            drop(tx);
            let result = worker.join().unwrap();
            if case == Case::Intact {
                assert_eq!(result.unwrap(), COUNT);
            } else if result.is_ok() {
                accepted.push(case);
            }
        }
        assert!(
            accepted.is_empty(),
            "accepted damaged mono recordings: {accepted:?}"
        );
    }

    #[test]
    fn mono_writer_latches_an_empty_callback_after_a_valid_buffer() {
        let (mut tx, mut rx) = RingBuffer::new(4);
        let status = Status::default();
        receive(&mut tx, &status, 48, &[]);
        assert!(!status.error.load(Acquire));
        for buf in [&[0.0][..], &[], &[0.5]] {
            receive(&mut tx, &status, 48, buf);
        }
        assert!(status.error.load(Acquire));
        assert_eq!(status.frames.load(Acquire), 1);
        assert_eq!(rx.pop().unwrap(), 0.0);
        assert!(rx.pop().is_err());
    }

    #[test]
    fn overflow_and_nonfinite_input_latch_fault_without_silent_holes() {
        for block in [&[0.; 5][..], &[f32::NAN][..]] {
            let (mut tx, mut rx) = RingBuffer::new(4);
            let status = Status::default();
            receive(&mut tx, &status, 48, block);
            receive(&mut tx, &status, 48, &[0.1]);
            assert!(status.error.load(Acquire));
            assert!(rx.pop().is_err());
        }
    }
}
