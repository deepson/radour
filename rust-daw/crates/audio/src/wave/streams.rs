// SPDX-License-Identifier: GPL-3.0-or-later
//! Select a local audio stream using its absolute FFmpeg stream index.
//! Linux only. Disk I/O and external processes belong on an offline worker.
//! The extracted Float32 WAV starts at decoded frame zero. Inspect the report
//! separately for the media timeline position and codec priming information.
use super::{
    Encoding,
    writer::{Container as OutputContainer, Spec, WaveWriter},
};
use local::{Container, Destination, Input};
use serde::Serialize;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

mod local;
mod metadata;
mod process;

const LIMIT: u64 = 2 << 30;

fn bad(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

#[derive(Debug, Serialize)]
pub struct Probe {
    pub container: String,
    pub streams: Vec<Stream>,
}

#[derive(Debug, Serialize)]
pub struct Stream {
    /// Absolute index in the input, including video and subtitle tracks.
    pub index: u32,
    pub codec: String,
    /// Explicit FFmpeg decoder selected by this importer.
    pub decoder: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub rate: u32,
    pub channels: u16,
    pub time_base: String,
    pub start_pts: Option<i64>,
    pub duration_ts: Option<u64>,
    /// Container timestamps mapped to the source sample rate. These may
    /// include priming or padding and may be absent from the source.
    pub start_frames: Option<i64>,
    pub duration_frames: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub container: String,
    pub stream: Stream,
    /// Exact number of decoded frames in the output WAV.
    pub frames: u64,
    pub bytes: u64,
    /// Initial Skip Samples side data or the first Vorbis overlap in frames.
    pub skip_samples: u64,
    /// False if publication succeeded but the final parent sync failed.
    pub directory_synced: bool,
}

/// List audio tracks in a local container without opening any referenced media.
pub fn probe(source: &Path) -> io::Result<Probe> {
    metadata::tracks(&Input::new(source)?)
}

/// Decode one audio track, without applying timeline offset, mixing or SRC.
/// Require a new output file in an existing trusted local directory.
pub fn extract(source: &Path, stream_index: u32, output: &Path) -> io::Result<Report> {
    let destination = Destination::new(output)?;
    let input = Input::new(source)?;
    let probe = metadata::tracks(&input)?;
    let stream = probe
        .streams
        .into_iter()
        .find(|s| s.index == stream_index)
        .ok_or_else(|| invalid("No audio track at the requested absolute stream index"))?;
    let decoder = stream
        .decoder
        .as_deref()
        .ok_or_else(|| invalid("Unsupported audio codec"))?;
    let (skip_samples, manual) = metadata::priming(&input, &stream)?;
    let stride = u64::from(stream.channels) * 4;
    let mut raw = destination.scratch()?;
    // A single Vorbis page can cause the automatic decoder trim to take
    // 128 real samples off the end. Use its explicit final granule instead.
    let count = process::decode(&input, stream.index, decoder, manual, &mut raw, LIMIT)?;
    input.check()?;
    if count == 0 || !count.is_multiple_of(stride) {
        return Err(bad("Missing or incomplete decoded audio frames"));
    }
    let leading = if manual { skip_samples } else { 0 };
    raw.seek(SeekFrom::Start(leading * stride))?;
    let frames = playable(
        &input,
        &stream,
        skip_samples,
        manual,
        (count / stride)
            .checked_sub(leading)
            .ok_or_else(|| bad("Missing audio after codec delay"))?,
    )?;
    let spec = Spec {
        rate: stream.rate,
        channels: stream.channels,
        frames,
        encoding: Encoding::F32,
        time_reference: None,
        tpdf_seed: None,
    };
    let bytes = spec.file_bytes()?;
    if bytes > LIMIT {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let mut temp = destination.wav()?;
    write_and_verify(&mut raw, temp.as_file_mut(), spec)?;
    drop(raw);
    let directory_synced = destination.publish(temp, &input)?;
    Ok(Report {
        container: probe.container,
        stream,
        frames,
        bytes,
        skip_samples,
        directory_synced,
    })
}

fn playable(
    input: &Input<'_>,
    stream: &Stream,
    skip: u64,
    manual: bool,
    decoded: u64,
) -> io::Result<u64> {
    let Some(duration) = stream.duration_frames else {
        return Ok(decoded);
    };
    let mismatch = || bad("Decoded audio length disagrees with the selected stream");
    let (expected, tail) = match (input.container, stream.codec.as_str()) {
        (Container::Mp3, "mp3") if duration > decoded && skip > 0 => {
            let text = process::mp3_padding(input, stream.index)?;
            super::mp3::check(&text, stream.rate, duration, skip, decoded)?;
            return Ok(decoded);
        }
        (Container::Ogg, "opus") => (duration.checked_sub(skip).ok_or_else(mismatch)?, 0),
        (Container::Ogg, "vorbis") if manual => (duration, 8192),
        // A delayed AAC track may still yield a full final codec block.
        (Container::Mov, "aac") => (duration, 1024),
        // Matroska has coarse timestamps. Use the actual decoder output
        // without applying the clip duration or a DURATION tag.
        (Container::Matroska, _) => return Ok(decoded),
        _ => (duration, 0),
    };
    if expected == 0 || decoded < expected || decoded - expected > tail {
        return Err(mismatch());
    }
    Ok(expected)
}

fn write_and_verify(raw: &mut File, file: &mut File, spec: Spec) -> io::Result<()> {
    let mut writer = WaveWriter::new(&mut *file, spec)?;
    let channels = usize::from(spec.channels);
    let mut bytes = vec![0; 1024 * channels * 4];
    let mut pcm = vec![0.; 1024 * channels];
    let mut checksum = blake3::Hasher::new();
    for at in (0..spec.frames).step_by(1024) {
        let n = (spec.frames - at).min(1024) as usize * channels;
        let block = &mut bytes[..4 * n];
        raw.read_exact(block)?;
        checksum.update(block);
        for (sample, word) in pcm[..n].iter_mut().zip(block.as_chunks::<4>().0) {
            *sample = f32::from_le_bytes(*word);
        }
        writer.write_interleaved(&pcm[..n])?;
    }
    writer.finish()?;
    file.sync_all()?;
    let layout = spec.verify_header(OutputContainer::Wav, file)?;
    file.seek(SeekFrom::Start(layout.offset))?;
    let actual = blake3::Hasher::new().update_reader(file)?.finalize();
    if actual != checksum.finalize() {
        return Err(bad("Written WAV payload differs from the decoded audio"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
