// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared block decoder for peak calculation and recording recovery.
//! Never opened on the realtime callback.
use super::model::Source;
type Result<T> = std::result::Result<T, String>;
#[cfg(all(test, target_os = "linux"))]
mod parity;
pub(super) const BLOCK: u64 = 32768;
use daw_lab_audio::wave::WaveLayout;
pub(super) use decoder::Reader;

/// Only for waveform jobs. Capture recovery continues to use the independent
/// recording checks below, including full container and mono validation.
pub(super) enum WaveReader {
    Pcm {
        file: std::fs::File,
        layout: WaveLayout,
        channel: u16,
        scratch: Vec<u8>,
    },
    #[cfg(unix)]
    Flac {
        source: Box<daw_lab_audio::wave::flac::FlacReader>,
        channel: u16,
    },
    Other(Reader),
}

impl WaveReader {
    pub fn open(src: &Source, rate: u32) -> Result<Self> {
        use std::io::Seek;
        let mut file = std::fs::File::open(&src.file).map_err(|e| e.to_string())?;
        if let Ok(layout) = WaveLayout::inspect(&mut file) {
            if layout.rate() != rate || src.channel >= layout.channels() {
                return Err(crate::tr("Частота или канал источника").into());
            }
            return Ok(Self::Pcm {
                file,
                layout,
                channel: src.channel,
                scratch: Vec::new(),
            });
        }
        #[cfg(unix)]
        if let Ok(source) = daw_lab_audio::wave::flac::FlacReader::open(&file) {
            if source.rate() != rate || src.channel >= source.channels() {
                return Err(crate::tr("Частота или канал источника").into());
            }
            return Ok(Self::Flac {
                source: Box::new(source),
                channel: src.channel,
            });
        }
        // Give the same file descriptor back, even if an import moved or
        // replaced the path while we read the header.
        file.rewind().map_err(|e| e.to_string())?;
        Reader::open_file(src, rate, file).map(Self::Other)
    }
    pub fn read(&mut self, at: u64) -> Result<Vec<f32>> {
        match self {
            Self::Other(other) => other.read(at),
            #[cfg(unix)]
            Self::Flac { source, channel } => {
                let count = source.frames().saturating_sub(at).min(BLOCK) as usize;
                if count == 0 {
                    return Err(crate::tr("Нет данных источника").into());
                }
                let mut out = vec![0.; count];
                source
                    .read_channel(*channel, at, &mut out)
                    .map_err(|e| e.to_string())?;
                Ok(out)
            }
            Self::Pcm {
                file,
                layout,
                channel,
                scratch,
            } => {
                let count = layout.frames().saturating_sub(at).min(BLOCK) as usize;
                if count == 0 {
                    return Err(crate::tr("Нет данных источника").into());
                }
                let bytes = layout.scratch_bytes(count).ok_or(crate::tr("Размер PCM"))?;
                if scratch.len() < bytes {
                    scratch.resize(bytes, 0)
                }
                let mut out = vec![0.; count];
                layout
                    .read_channel(file, *channel, at, &mut out, scratch)
                    .map_err(|e| e.to_string())?;
                Ok(out)
            }
        }
    }
}
impl Reader {
    fn open(src: &Source, rate: u32) -> Result<Self> {
        let file = std::fs::File::open(&src.file).map_err(|e| e.to_string())?;
        Self::open_file(src, rate, file)
    }
    pub fn recording(path: &std::path::Path, rate: u32) -> Result<Self> {
        let r = Self::open(
            &Source {
                file: path.to_owned(),
                channel: 0,
                gain: 1.,
            },
            rate,
        )?;
        r.mono_length()?;
        #[cfg(target_os = "linux")]
        r.check_recording()?;
        Ok(r)
    }
}
#[cfg(target_os = "linux")]
mod decoder {
    use super::*;
    use std::{ffi::c_void, os::fd::AsRawFd, ptr::NonNull};
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        frames: i64,
        rate: i32,
        channels: i32,
        format: i32,
        sections: i32,
        seekable: i32,
    }
    #[link(name = "sndfile")]
    unsafe extern "C" {
        fn sf_open_fd(fd: i32, mode: i32, info: *mut Info, close: i32) -> *mut c_void;
        fn sf_seek(file: *mut c_void, offset: i64, whence: i32) -> i64;
        fn sf_readf_float(file: *mut c_void, data: *mut f32, frames: i64) -> i64;
        fn sf_close(file: *mut c_void) -> i32;
    }
    pub(crate) struct Reader {
        handle: NonNull<c_void>,
        file: std::fs::File,
        format: i32,
        frames: u64,
        width: usize,
        channel: usize,
    }
    impl Drop for Reader {
        fn drop(&mut self) {
            // SAFETY: this worker owns the only handle. The fd remains open through Drop.
            unsafe {
                sf_close(self.handle.as_ptr());
            }
        }
    }
    impl Reader {
        pub(super) fn open_file(src: &Source, rate: u32, file: std::fs::File) -> Result<Self> {
            let mut info = Info::default();
            // SAFETY: SFM_READ. Valid writable SF_INFO and borrowed fd, close_desc = 0.
            let handle = NonNull::new(unsafe { sf_open_fd(file.as_raw_fd(), 0x10, &mut info, 0) })
                .ok_or(crate::tr("Формат файла"))?;
            let r = Self {
                handle,
                file,
                format: info.format,
                frames: info.frames as u64,
                width: info.channels as usize,
                channel: src.channel as usize,
            };
            if info.frames < 0
                || info.rate != rate as i32
                || !(1..=64).contains(&r.width)
                || r.channel >= r.width
            {
                return Err(crate::tr("Частота или канал источника").into());
            }
            Ok(r)
        }
        // Only allow lossless native take formats here. The waveform
        // decoder remains open to other imported sources. libsndfile can
        // report fewer frames than a truncated RIFF header declared.
        pub(super) fn check_recording(&self) -> Result<()> {
            use std::os::unix::fs::FileExt;
            // sndfile.h: WAV, W64, WAVEX, FLAC, CAF, RF64 and PCM16/24, float.
            if !matches!(
                self.format & 0x0fff0000,
                0x010000 | 0x0b0000 | 0x130000 | 0x170000 | 0x180000 | 0x220000
            ) || !matches!(self.format & 0xffff, 2 | 3 | 6)
                || self.frames == 0
            {
                return Err(crate::tr("Неизвестный формат или пустой дубль").into());
            }
            let mut h = [0u8; 28];
            self.file
                .read_exact_at(&mut h, 0)
                .map_err(|e| e.to_string())?;
            let len = self.file.metadata().map_err(|e| e.to_string())?.len();
            let declared = match &h[..4] {
                b"RIFF" => u64::from(u32::from_le_bytes(h[4..8].try_into().unwrap())) + 8,
                b"riff" => u64::from_le_bytes(h[16..24].try_into().unwrap()),
                b"RF64" if &h[12..16] == b"ds64" => {
                    u64::from_le_bytes(h[20..28].try_into().unwrap()).saturating_add(8)
                }
                _ => 0,
            };
            if declared > len {
                return Err(crate::tr("Незавершённый контейнер записи").into());
            }
            Ok(())
        }
        pub fn mono_length(&self) -> Result<usize> {
            if self.width != 1 {
                return Err(crate::tr("Ожидался один канал в источнике дубля").into());
            }
            self.frames
                .try_into()
                .map_err(|_| crate::tr("Длина источника").into())
        }
        pub fn read(&mut self, at: u64) -> Result<Vec<f32>> {
            let n = self.frames.saturating_sub(at).min(BLOCK) as usize;
            if n == 0 {
                return Err(crate::tr("Нет данных источника").into());
            }
            let mut data = vec![0f32; n * self.width];
            // SAFETY: one live handle on this thread. n frames of width floats
            // are allocated, including all interleaved channels.
            unsafe {
                if sf_seek(self.handle.as_ptr(), at as i64, 0) != at as i64
                    || sf_readf_float(self.handle.as_ptr(), data.as_mut_ptr(), n as i64) != n as i64
                {
                    return Err(crate::tr("Обрыв PCM").into());
                }
            }
            if self.width != 1 {
                for i in 0..n {
                    data[i] = data[i * self.width + self.channel];
                }
                data.truncate(n);
                data.shrink_to_fit();
            }
            Ok(data)
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod decoder {
    use super::*;
    pub(crate) struct Reader(hound::WavReader<std::io::BufReader<std::fs::File>>, usize);
    impl Reader {
        pub(super) fn open_file(src: &Source, rate: u32, file: std::fs::File) -> Result<Self> {
            let reader =
                hound::WavReader::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
            if reader.spec().sample_rate != rate || reader.spec().channels <= src.channel {
                return Err(crate::tr("Частота или канал").into());
            }
            Ok(Self(reader, usize::from(src.channel)))
        }
        pub fn mono_length(&self) -> Result<usize> {
            if self.0.spec().channels != 1 {
                return Err(crate::tr("Ожидался один канал в источнике дубля").into());
            }
            Ok(self.0.duration() as usize)
        }
        pub fn read(&mut self, at: u64) -> Result<Vec<f32>> {
            self.0
                .seek(at.try_into().map_err(|_| crate::tr("Позиция"))?)
                .map_err(|e| e.to_string())?;
            let spec = self.0.spec();
            let stride = spec.channels as usize;
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            if spec.sample_format == hound::SampleFormat::Float {
                self.0
                    .samples::<f32>()
                    .skip(self.1)
                    .step_by(stride)
                    .take(BLOCK as usize)
                    .map(|r| r.map_err(|e| e.to_string()))
                    .collect()
            } else {
                self.0
                    .samples::<i32>()
                    .skip(self.1)
                    .step_by(stride)
                    .take(BLOCK as usize)
                    .map(|r| r.map(|n| n as f32 / scale).map_err(|e| e.to_string()))
                    .collect()
            }
        }
    }
}
