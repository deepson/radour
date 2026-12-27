// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Codec, Quality, Source, Stage, stage::RAW};
use crate::wave::resample::output_frames;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub(super) const MAX_OUTPUT_BYTES: u64 = 3 << 30;
pub(super) const TITLE: &str = "Radour";

impl Codec {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Opus => "opus",
            Self::Mp3 => "mp3",
            Self::Vorbis => "vorbis",
        }
    }
    pub(super) fn filename(self) -> &'static str {
        match self {
            Self::Flac => "render.flac",
            Self::Opus => "render.opus",
            Self::Mp3 => "render.mp3",
            Self::Vorbis => "render.ogg",
        }
    }
    pub(super) fn demuxer(self) -> &'static str {
        match self {
            Self::Opus | Self::Vorbis => "ogg",
            _ => self.name(),
        }
    }
    pub(super) fn preset(self, quality: Quality, channels: u16) -> &'static str {
        let options = match self {
            Self::Flac => ["2", "5", "8"],
            Self::Opus if channels == 1 => ["32000", "64000", "96000"],
            Self::Opus => ["64000", "128000", "192000"],
            Self::Mp3 => ["96000", "192000", "320000"],
            Self::Vorbis => ["2", "5", "8"],
        };
        match quality {
            Quality::Compact => options[0],
            Quality::Standard => options[1],
            Quality::High => options[2],
        }
    }
    pub(super) fn rate(self, source: &Source<'_>) -> u32 {
        if self == Self::Opus {
            48000
        } else {
            source.layout.rate()
        }
    }
    pub(super) fn frames(self, source: &Source<'_>) -> io::Result<u64> {
        output_frames(
            source.layout.frames(),
            source.layout.rate(),
            self.rate(source),
        )
    }
}

pub(super) fn command(executable: &str, cwd: &Path) -> Command {
    let mut cmd = Command::new(executable);
    // In particular, do not inherit FFREPORT or a user-controlled PATH.
    cmd.current_dir(cwd)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .args(["-hide_banner", "-loglevel", "error"]);
    cmd
}

pub(super) fn ffmpeg(cwd: &Path) -> Command {
    let mut cmd = command("/usr/bin/ffmpeg", cwd);
    cmd.args([
        "-nostdin",
        "-xerror",
        "-n",
        "-filter_threads",
        "1",
        "-threads",
        "1",
    ]);
    cmd
}

pub(super) fn encode(
    source: &Source<'_>,
    stage: &Stage<'_>,
    codec: Codec,
    quality: Quality,
) -> io::Result<()> {
    let channels = source.layout.channels();
    let preset = codec.preset(quality, channels);
    let mut cmd = ffmpeg(&stage.package());
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        source.raw,
        "-f",
        source.raw,
        "-ar",
        &source.layout.rate().to_string(),
        "-ac",
        &channels.to_string(),
        "-i",
        &format!("../{RAW}"),
        "-map",
        "0:a:0",
        "-vn",
        "-sn",
        "-dn",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-metadata",
        &format!("title={TITLE}"),
        "-metadata",
        &format!("album={}", quality.name()),
        "-threads",
        "1",
    ]);
    match codec {
        // An explicit block size lets the encoder accept even a one-frame
        // final packet without trying to use 1 as the FLAC block size.
        Codec::Flac => cmd.args([
            "-c:a",
            "flac",
            "-frame_size",
            "4096",
            "-compression_level",
            preset,
        ]),
        Codec::Mp3 => cmd.args(["-c:a", "libmp3lame", "-b:a", preset, "-write_xing", "1"]),
        Codec::Opus => {
            // swresample rounds a fractional final frame up. Limit to the
            // same nearest-frame duration as the offline session converter.
            let filter = format!("aresample=48000,atrim=end_sample={}", codec.frames(source)?);
            cmd.args([
                "-c:a", "libopus", "-b:a", preset, "-vbr", "on", "-af", &filter,
            ])
        }
        // Splitting the Ogg stream into short pages exposes an intermediate
        // granule position even for short clips. This avoids FFmpeg treating
        // the first 128 samples as part of the end trim on a single page.
        Codec::Vorbis => cmd.args([
            "-c:a",
            "libvorbis",
            "-q:a",
            preset,
            "-page_duration",
            "5000",
        ]),
    };
    let status = cmd
        .arg("-fs")
        .arg(MAX_OUTPUT_BYTES.to_string())
        .arg(codec.filename())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "FFmpeg could not encode {} ({status})",
            codec.name()
        )));
    }
    Ok(())
}
