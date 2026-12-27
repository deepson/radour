// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline delivery through locally installed FFmpeg and ffprobe on Linux.
//! No network protocols, arbitrary encoder options or user-supplied media tags.
//! Each batch is verified before one atomic rename into a new directory.
use serde::Serialize;
use stage::{Source, Stage};
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::str::FromStr;

mod codec;
mod stage;
mod verify;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Flac,
    Opus,
    Mp3,
    Vorbis,
}

impl FromStr for Codec {
    type Err = io::Error;
    fn from_str(name: &str) -> io::Result<Self> {
        match name {
            "flac" => Ok(Self::Flac),
            "opus" => Ok(Self::Opus),
            "mp3" => Ok(Self::Mp3),
            "vorbis" => Ok(Self::Vorbis),
            _ => Err(invalid("Expected flac, opus, mp3 or vorbis")),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Compact,
    #[default]
    Standard,
    High,
}

impl FromStr for Quality {
    type Err = io::Error;
    fn from_str(name: &str) -> io::Result<Self> {
        match name {
            "compact" => Ok(Self::Compact),
            "standard" => Ok(Self::Standard),
            "high" => Ok(Self::High),
            _ => Err(invalid("Expected compact, standard or high")),
        }
    }
}

impl Quality {
    fn name(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::High => "high",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Output {
    pub codec: Codec,
    pub filename: &'static str,
    pub preset: &'static str,
    pub rate: u32,
    pub channels: u16,
    /// Frame count of the actual decoder output, after codec priming and padding.
    pub frames: u64,
    pub bytes: u64,
    /// Measured file bitrate, including container, tags and framing.
    pub file_bps: u64,
    /// Nominal or measured stream bitrate from ffprobe, if available.
    pub stream_bps: Option<u64>,
    pub start_pts: Option<i64>,
    pub skip_samples: u64,
    pub duration_ts: u64,
    pub time_base: String,
    pub title: &'static str,
    pub album: &'static str,
    pub lossless_verified: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub frames: u64,
    pub quality: Quality,
    pub outputs: Vec<Output>,
    /// False means the rename succeeded but the final parent sync failed.
    pub directory_synced: bool,
}

impl Report {
    fn write_table(&self, path: &Path) -> io::Result<()> {
        let mut file = File::create_new(path)?;
        writeln!(
            file,
            "file\tcodec\tquality\tpreset\tinput_hz\tinput_bits\tinput_frames\thz\tchannels\tdecoded_frames\tbytes\tfile_bps\tstream_bps\tstart_pts\tskip_samples\tduration_ts\ttime_base\ttitle\talbum\tlossless_verified"
        )?;
        for out in &self.outputs {
            writeln!(
                file,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                out.filename,
                out.codec.name(),
                self.quality.name(),
                out.preset,
                self.rate,
                self.bits,
                self.frames,
                out.rate,
                out.channels,
                out.frames,
                out.bytes,
                out.file_bps,
                out.stream_bps.map(|v| v.to_string()).unwrap_or_default(),
                out.start_pts.map(|v| v.to_string()).unwrap_or_default(),
                out.skip_samples,
                out.duration_ts,
                out.time_base,
                out.title,
                out.album,
                out.lossless_verified
            )?;
        }
        file.sync_all()
    }
}

/// Encode one or more distinct formats from a regular 44.1/48 kHz mono/stereo
/// PCM16/24 WAV. Float32 within [-1, 1] is accepted for lossy-only batches.
/// The destination parent must exist and be trusted. Symlinks are rejected.
/// The source is never edited. No input metadata is copied into the package.
pub fn encode_set(
    source: &Path,
    out: &Path,
    formats: &[Codec],
    quality: Quality,
) -> io::Result<Report> {
    run(source, out, formats, quality, codec::encode)
}

fn run(
    source: &Path,
    out: &Path,
    formats: &[Codec],
    quality: Quality,
    mut encode: impl FnMut(&Source<'_>, &Stage<'_>, Codec, Quality) -> io::Result<()>,
) -> io::Result<Report> {
    if formats.is_empty()
        || formats.len() > 4
        || formats
            .iter()
            .enumerate()
            .any(|(i, f)| formats[..i].contains(f))
    {
        return Err(invalid("Select one or more distinct delivery formats"));
    }
    let stage = Stage::new(out)?;
    let source = Source::snapshot(source, stage.root(), formats)?;
    let mut report = Report {
        rate: source.layout.rate(),
        channels: source.layout.channels(),
        frames: source.layout.frames(),
        bits: (source.layout.encoding().width() * 8) as u16,
        quality,
        outputs: Vec::with_capacity(formats.len()),
        directory_synced: false,
    };
    for &codec in formats {
        source.check()?;
        encode(&source, &stage, codec, quality)?;
    }
    for &codec in formats {
        source.check()?;
        report.outputs.push(
            verify::output(&source, &stage, codec, quality).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("Failed to verify {}: {e}", codec.filename()),
                )
            })?,
        );
    }
    report.write_table(&stage.package().join("report.tsv"))?;
    report.directory_synced = stage.publish(&source)?;
    Ok(report)
}

#[cfg(test)]
mod tests;
