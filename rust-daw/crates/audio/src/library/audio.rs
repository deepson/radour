use super::scan::Progress;
use crate::wave::flac::Source;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Error, ErrorKind, Seek};
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::Path;
use symphonia::core::{
    codecs::audio::{
        AudioDecoder,
        well_known::{CODEC_ID_PCM_F32LE, CODEC_ID_PCM_F64LE},
    },
    common::Limit,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::{MetadataOptions, StandardTag},
    units::Timestamp,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Wav,
    Flac,
}

impl Format {
    pub(super) fn from_path(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "wav" | "wave" => Some(Self::Wav),
            "flac" => Some(Self::Flac),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Metadata {
    pub format: Format,
    pub rate: u32,
    pub channels: usize,
    pub bits: Option<u32>,
    pub frames: u64,
    /// Full-file absolute maxima across all channels, up to 128 equal time bins.
    pub peaks: Vec<f32>,
    pub title: String,
    pub artist: String,
    /// Embedded tags only. No tempo or key inference.
    pub bpm: Option<f32>,
    pub key: String,
}

impl Metadata {
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate)
    }
}

#[derive(Debug)]
pub struct Preview {
    pub rate: u32,
    pub channels: usize,
    pub interleaved: Vec<f32>,
}

fn invalid(message: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::InvalidData, message.to_string())
}

pub(crate) struct Reader {
    demux: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    info: Metadata,
    // Catalog zoom and native FLAC share one decoded packet, even across gaps.
    // None forces a clean seek if a decoder or continuity check failed.
    cached: Option<Range<u64>>,
    packet: Vec<f32>,
    source: Option<Source>,
}

impl Reader {
    fn open(file: &File, format: Format) -> io::Result<Self> {
        let mut magic = [0; 4];
        file.read_exact_at(&mut magic, 0)?;
        if magic
            != match format {
                Format::Wav => *b"RIFF",
                Format::Flac => *b"fLaC",
            }
        {
            return Err(invalid("unexpected audio header"));
        }
        let mut input = file.try_clone()?;
        let expected = match format {
            Format::Wav => crate::wave::catalog_wave_frames(&mut input)?,
            Format::Flac => None,
        };
        input.rewind()?;
        let stream = MediaSourceStream::new(Box::new(input), Default::default());
        let reader = Self::from_stream(stream, format, None)?;
        if expected.is_some_and(|frames| frames != reader.info.frames) {
            return Err(invalid("inconsistent WAV frame count"));
        }
        Ok(reader)
    }

    pub(crate) fn flac(file: &File) -> io::Result<Self> {
        let source = Source::new(file)?;
        Self::from_stream(source.stream(), Format::Flac, Some(source))
    }

    fn probe(stream: MediaSourceStream<'static>) -> io::Result<Box<dyn FormatReader>> {
        let options = MetadataOptions::default()
            .limit_tag_bytes(Limit::Maximum(65536))
            .limit_visual_bytes(Limit::Maximum(0));
        symphonia::default::get_probe()
            .probe(&Hint::new(), stream, Default::default(), options)
            .map_err(invalid)
    }

    fn from_stream(
        stream: MediaSourceStream<'static>,
        format: Format,
        source: Option<Source>,
    ) -> io::Result<Self> {
        let mut demux = Self::probe(stream)?;
        let track = demux
            .default_track(TrackType::Audio)
            .ok_or_else(|| invalid("no track"))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|c| c.audio())
            .ok_or_else(|| invalid("no audio codec"))?;
        let rate = params.sample_rate.unwrap_or(0);
        let channels = params.channels.as_ref().map_or(0, |c| c.count());
        let frames = track.num_frames.unwrap_or(0);
        if !(1..=384000).contains(&rate) || !(1..=32).contains(&channels) || frames == 0 {
            return Err(invalid("unsupported rate, channel count or missing length"));
        }
        let bits = match params.codec {
            CODEC_ID_PCM_F32LE => Some(32),
            CODEC_ID_PCM_F64LE => Some(64),
            _ => params.bits_per_sample,
        };
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &Default::default())
            .map_err(invalid)?;
        let mut info = Metadata {
            format,
            rate,
            channels,
            bits,
            frames,
            peaks: vec![],
            title: String::new(),
            artist: String::new(),
            bpm: None,
            key: String::new(),
        };
        if let Some(revision) = demux.metadata().skip_to_latest() {
            for tag in &revision.media.tags {
                let value = tag.raw.value.to_string();
                if value.len() > 1024 || value.contains(char::is_control) {
                    continue;
                }
                match (&tag.std, tag.raw.key.to_ascii_uppercase().as_str()) {
                    (Some(StandardTag::Artist(_)), _) => info.artist = value,
                    (Some(StandardTag::TrackTitle(_)), _) => info.title = value,
                    (Some(StandardTag::Bpm(_)), _) | (_, "BPM" | "TEMPO") => {
                        info.bpm = value
                            .parse::<f32>()
                            .ok()
                            .filter(|v| v.is_finite() && *v > 0.);
                    }
                    (Some(StandardTag::InitialKey(_)), _)
                    | (_, "KEY" | "INITIALKEY" | "INITIAL_KEY") => info.key = value,
                    _ => {}
                }
            }
        }
        Ok(Self {
            demux,
            decoder,
            info,
            cached: Some(0..0),
            packet: Vec::new(),
            source,
        })
    }

    pub(super) fn checked(file: &File, info: &Metadata) -> io::Result<Self> {
        // The scan reads tags once. Random access ignores pictures and untrusted
        // seek tables, and can restart from the pinned descriptor after a seek.
        let reader = match info.format {
            Format::Flac => Self::flac(file)?,
            Format::Wav => Self::open(file, Format::Wav)?,
        };
        let channels = reader.info.channels;
        let rate = reader.info.rate;
        if reader.info.frames != info.frames || channels != info.channels || rate != info.rate {
            return Err(invalid("metadata changed, rescan"));
        }
        Ok(reader)
    }

    pub(crate) fn info(&self) -> &Metadata {
        &self.info
    }

    fn seek_to(demux: &mut dyn FormatReader, start: u64) -> io::Result<u64> {
        let target = SeekTo::Timestamp {
            ts: Timestamp::new(i64::try_from(start).map_err(invalid)?),
            track_id: 0,
        };
        let pos = demux
            .seek(SeekMode::Accurate, target)
            .map_err(invalid)?
            .actual_ts
            .get() as u64;
        if pos > start {
            return Err(invalid("seek overshot"));
        }
        Ok(pos)
    }

    fn seek(&mut self, at: u64) -> io::Result<u64> {
        self.decoder.reset();
        let Some(source) = &self.source else {
            return Self::seek_to(self.demux.as_mut(), at);
        };
        // Symphonia 0.6.1 may retain the prior FLAC sequence number on a
        // backward seek. Start with a clean parser. A byte bisection can land
        // in a large final packet with no following sync. Try progressively
        // earlier positions, then decode forward with continuity checks.
        let mut back = source.max_block();
        let mut target = at;
        loop {
            self.demux = Self::probe(source.stream())?;
            if target == 0 || target < source.min_block() {
                return Ok(0);
            }
            if let Ok(pos) = Self::seek_to(self.demux.as_mut(), target) {
                return Ok(pos);
            }
            target = target.saturating_sub(back);
            back *= 2;
        }
    }

    fn decode(&mut self, pos: u64) -> io::Result<u64> {
        let channels = self.info.channels;
        let packet = self
            .demux
            .next_packet()
            .map_err(invalid)?
            .ok_or_else(|| invalid("unexpected end of audio"))?;
        if packet.pts.get() != pos as i64 {
            return Err(invalid("non-contiguous packet"));
        }
        let decoded = self.decoder.decode(&packet).map_err(invalid)?;
        let n = decoded.frames() as u64;
        let spec = decoded.spec();
        if n == 0
            || spec.channels().count() != channels
            || spec.rate() != self.info.rate
            || n > self.info.frames.saturating_sub(pos)
        {
            return Err(invalid("invalid audio packet"));
        }
        self.packet.resize(decoded.samples_interleaved(), 0.);
        decoded.copy_to_slice_interleaved(&mut self.packet);
        let end = pos + n;
        if end == self.info.frames && self.demux.next_packet().map_err(invalid)?.is_some() {
            return Err(invalid("audio beyond declared length"));
        }
        Ok(end)
    }

    /// Borrow the tail of the decoded packet containing `at`, starting exactly
    /// at that frame. Do not publish a packet until its extent is validated.
    pub(crate) fn packet_from(&mut self, at: u64) -> io::Result<&[f32]> {
        if at >= self.info.frames {
            return Err(ErrorKind::InvalidInput.into());
        }
        if self.cached.as_ref().is_none_or(|span| !span.contains(&at)) {
            // The final FLAC packet may be short. For every other packet
            // STREAMINFO guarantees at least min_block frames. A gap shorter
            // than that cannot skip the packet containing our target.
            let step = self.source.as_ref().map_or(1, Source::min_block).max(1);
            let mut pos = match self.cached.take() {
                Some(span) if at >= span.end && at - span.end < step => span.end,
                _ => self.seek(at)?,
            };
            loop {
                let end = self.decode(pos)?;
                if at < end {
                    self.cached = Some(pos..end);
                    break;
                }
                pos = end;
            }
        }
        let offset = (at - self.cached.as_ref().unwrap().start) as usize * self.info.channels;
        Ok(&self.packet[offset..])
    }

    pub(crate) fn read(
        &mut self,
        mut start: u64,
        end: u64,
        mut visit: impl FnMut(&[f32]) -> io::Result<()>,
    ) -> io::Result<()> {
        if start > end || end > self.info.frames {
            return Err(ErrorKind::InvalidInput.into());
        }
        let channels = self.info.channels;
        let check_float = self.info.format == Format::Wav;
        while start < end {
            let packet = self.packet_from(start)?;
            let take = (end - start).min((packet.len() / channels) as u64);
            let pcm = &packet[..take as usize * channels];
            if check_float && pcm.iter().any(|s| !s.is_finite()) {
                return Err(invalid("non-finite sample"));
            }
            visit(pcm)?;
            start += take;
        }
        Ok(())
    }
}

pub(super) fn analyze(file: &File, format: Format, progress: &Progress) -> io::Result<Metadata> {
    let mut reader = Reader::open(file, format)?;
    let channels = reader.info.channels;
    let frames = reader.info.frames;
    let bins = frames.min(128);
    let mut peaks = vec![0f32; bins as usize];
    let mut index = 0;
    reader.read(0, frames, |pcm| {
        progress.check()?;
        for frame in pcm.chunks_exact(channels) {
            let bin = (index * bins / frames) as usize;
            for x in frame {
                peaks[bin] = peaks[bin].max(x.abs());
            }
            index += 1;
        }
        Ok(())
    })?;
    reader.info.peaks = peaks;
    Ok(reader.info)
}

pub(super) fn preview(
    file: &File,
    info: &Metadata,
    start: u64,
    frames: u32,
    db: f32,
) -> io::Result<Preview> {
    let mut reader = Reader::checked(file, info)?;
    let channels = info.channels;
    let rate = info.rate;
    let count = u64::from(frames).min(info.frames - start);
    let mut interleaved = Vec::with_capacity(count as usize * channels);
    reader.read(start, start + count, |pcm| {
        interleaved.extend_from_slice(pcm);
        Ok(())
    })?;
    // One gain across all channels, attenuate over-range float sources without
    // boosting quiet material. The final clamp covers rounding at the ceiling.
    let ceiling = crate::amp(db);
    let peak = info
        .peaks
        .iter()
        .chain(&interleaved)
        .fold(1.0f32, |p, x| p.max(x.abs()));
    for x in &mut interleaved {
        *x = (*x / peak).clamp(-1., 1.) * ceiling;
    }
    Ok(Preview {
        rate,
        channels,
        interleaved,
    })
}
