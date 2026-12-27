// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    Codec, Output, Quality, Source, Stage,
    codec::{MAX_OUTPUT_BYTES, TITLE, command, ffmpeg},
    stage::RAW,
};
use crate::wave::{WaveLayout, flac::FlacReader};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::process::{Command, Stdio};

fn damaged() -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        "Encoded audio does not match the delivery plan",
    )
}

/// Bound every pipe by the expected output size. On a read error terminate and
/// reap the child before dropping the private staging tree.
fn capture<T>(
    cmd: &mut Command,
    read: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let mut child = cmd.stdout(Stdio::piped()).spawn()?;
    let result = read(&mut child.stdout.take().expect("piped stdout"));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if !status.success() && result.is_ok() {
        return Err(io::Error::other(format!(
            "{} exited with {status}",
            cmd.get_program().to_string_lossy()
        )));
    }
    result
}

fn input(cmd: &mut Command, codec: Codec) -> &mut Command {
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        codec.demuxer(),
        "-f",
        codec.demuxer(),
    ])
}

fn probe(stage: &Stage<'_>, codec: Codec) -> io::Result<String> {
    let mut cmd = command("/usr/bin/ffprobe", &stage.package());
    input(&mut cmd, codec).args([
        "-read_intervals",
        "%+#1",
        "-show_entries",
        concat!(
            "packet_side_data=skip_samples:stream=codec_type,codec_name,channels,sample_rate,",
            "time_base,start_pts,duration_ts,bit_rate,bits_per_raw_sample:format=format_name:",
            "stream_tags=title,album:format_tags=title,album"
        ),
        "-of",
        "default=noprint_wrappers=1",
        codec.filename(),
    ]);
    read_probe(&mut cmd)
}

fn read_probe(cmd: &mut Command) -> io::Result<String> {
    capture(cmd, |stdout| {
        let mut text = String::new();
        stdout.take(16385).read_to_string(&mut text)?;
        if text.len() > 16384 {
            return Err(damaged());
        }
        Ok(text)
    })
}

fn verify_flac(source: &Source<'_>, stage: &Stage<'_>, file: &File) -> io::Result<()> {
    // An independent decoder: every signed PCM16 or PCM24 code is exactly
    // representable in normalized f32. Read the same raw snapshot as FFmpeg.
    let mut reader = FlacReader::open(file)?;
    let layout = WaveLayout {
        offset: 0,
        ..source.layout
    };
    if reader.frames() != layout.frames()
        || reader.channels() != layout.channels()
        || reader.encoding() != layout.encoding()
        || reader.rate() != layout.rate()
    {
        return Err(damaged());
    }
    let mut raw = File::open(stage.root().join(RAW))?;
    let channels = usize::from(layout.channels());
    let mut actual = vec![0.; 4096 * channels];
    let mut expected = vec![0.; 4096 * channels];
    let mut scratch = vec![0; layout.scratch_bytes(4096).ok_or_else(damaged)?];
    for at in (0..layout.frames()).step_by(4096) {
        let n = (layout.frames() - at).min(4096) as usize * channels;
        layout.read_interleaved(&mut raw, at, &mut expected[..n], &mut scratch)?;
        reader.read_interleaved(at, &mut actual[..n])?;
        if expected[..n] != actual[..n] {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "FLAC decoded PCM mismatch",
            ));
        }
    }
    Ok(())
}

fn verify_lossy(stage: &Stage<'_>, codec: Codec, frames: u64, channels: u16) -> io::Result<()> {
    let mut cmd = ffmpeg(&stage.package());
    input(&mut cmd, codec).args([
        "-i",
        codec.filename(),
        "-map",
        "0:a:0",
        "-c:a",
        "pcm_f32le",
        "-threads",
        "1",
        "-f",
        "f32le",
        "pipe:1",
    ]);
    capture(&mut cmd, |stdout| {
        let mut left = frames * u64::from(channels) * 4;
        let mut buffer = vec![0; 65536];
        while left > 0 {
            let n = left.min(buffer.len() as u64) as usize;
            stdout.read_exact(&mut buffer[..n])?;
            if buffer[..n]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|&v| !f32::from_le_bytes(v).is_finite())
            {
                return Err(damaged());
            }
            left -= n as u64;
        }
        if stdout.read(&mut [0])? != 0 {
            return Err(damaged());
        }
        Ok(())
    })
}

pub(super) fn output(
    source: &Source<'_>,
    stage: &Stage<'_>,
    codec: Codec,
    quality: Quality,
) -> io::Result<Output> {
    let filename = codec.filename();
    let path = stage.package().join(filename);
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(damaged());
    }
    let bytes = meta.len();
    if bytes >= MAX_OUTPUT_BYTES {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let file = File::open(path)?;
    file.sync_all()?;
    let text = probe(stage, codec)?;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or_else(damaged)?;
        // Also rejects extra streams or conflicting tag values.
        if fields.insert(key, value).is_some() {
            return Err(damaged());
        }
    }
    let field = |key: &str| fields.get(key).copied().ok_or_else(damaged);
    let number = |key: &str| field(key)?.parse::<u64>().map_err(|_| damaged());
    let rate = codec.rate(source);
    let channels = source.layout.channels();
    let frames = codec.frames(source)?;
    let preset = codec.preset(quality, channels);
    let duration_ts = number("duration_ts")?;
    let time_base = field("time_base")?;
    let units = time_base
        .strip_prefix("1/")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|v| *v != 0)
        .ok_or_else(damaged)?;
    let start_pts = match field("start_pts")? {
        "N/A" => None,
        s => Some(s.parse::<i64>().map_err(|_| damaged())?),
    };
    let stream_bps = match field("bit_rate")? {
        "N/A" => None,
        _ => Some(number("bit_rate")?),
    };
    let skip_samples = if fields.contains_key("skip_samples") {
        number("skip_samples")?
    } else {
        0
    };
    // Ogg Opus counts the pre-skip in its final granule position.
    let duration_frames = if codec == Codec::Opus {
        frames.checked_add(skip_samples).ok_or_else(damaged)?
    } else {
        frames
    };
    let ticks = u128::from(duration_ts) * u128::from(rate);
    if ticks != u128::from(duration_frames) * u128::from(units) {
        let scale = u128::from(units);
        if codec != Codec::Mp3 || !ticks.is_multiple_of(scale) {
            return Err(damaged());
        }
        let padded = u64::try_from(ticks / scale).map_err(|_| damaged())?;
        let mut cmd = command("/usr/bin/ffprobe", &stage.package());
        super::super::mp3::query(input(&mut cmd, codec), 0).arg(filename);
        super::super::mp3::check(&read_probe(&mut cmd)?, rate, padded, skip_samples, frames)?;
    }
    if field("codec_type")? != "audio"
        || field("codec_name")? != codec.name()
        || field("format_name")? != codec.demuxer()
        || field("TAG:title")? != TITLE
        || field("TAG:album")? != quality.name()
        || number("channels")? != u64::from(channels)
        || number("sample_rate")? != u64::from(rate)
        || (codec == Codec::Flac
            && number("bits_per_raw_sample")? != source.layout.encoding().width() as u64 * 8)
        || (codec == Codec::Mp3
            && (field("bit_rate")? != preset
                || start_pts
                    .and_then(|pts| u64::try_from(pts).ok())
                    .map(|pts| u128::from(pts) * u128::from(rate))
                    != Some(u128::from(skip_samples) * u128::from(units))))
    {
        return Err(damaged());
    }
    if codec == Codec::Flac {
        verify_flac(source, stage, &file)?;
    } else {
        verify_lossy(stage, codec, frames, channels)?;
    }
    let bps =
        (u128::from(bytes) * 8 * u128::from(rate) + u128::from(frames / 2)) / u128::from(frames);
    Ok(Output {
        codec,
        filename,
        preset,
        rate,
        channels,
        frames,
        bytes,
        file_bps: u64::try_from(bps).map_err(|_| damaged())?,
        stream_bps,
        start_pts,
        skip_samples,
        duration_ts,
        time_base: time_base.to_owned(),
        title: TITLE,
        album: quality.name(),
        lossless_verified: codec == Codec::Flac,
    })
}
