// SPDX-License-Identifier: GPL-3.0-or-later
use super::{
    bad,
    local::{Container, Input},
};
use std::io::{self, ErrorKind, Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const FFPROBE: &str = "/usr/bin/ffprobe";
const FFMPEG: &str = "/usr/bin/ffmpeg";

// The demuxer may inspect other streams before it selects an audio track.
// Keep that inspection to ordinary local audio, video and subtitle codecs.
const CODECS: &str = concat!(
    "aac,alac,ac3,eac3,flac,mp3float,mp3,opus,vorbis,",
    "pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le,pcm_s16be,pcm_s24be,pcm_s32be,pcm_f32be,",
    "h264,hevc,av1,libdav1d,vp8,vp9,ffv1,mpeg4,mpeg2video,mjpeg,png,rawvideo,prores,",
    "subrip,srt,ass,ssa,text,mov_text,webvtt",
);

fn command(source: &Input<'_>, executable: &str) -> io::Result<Command> {
    let mut cmd = Command::new(executable);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::from(source.cursor()?))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-max_alloc",
            "67108864",
        ]);
    if executable == FFMPEG {
        cmd.args(["-nostdin", "-xerror", "-filter_threads", "1"]);
    }
    let format = source.container.demuxer();
    cmd.args([
        "-threads",
        "1",
        "-protocol_whitelist",
        "fd",
        "-format_whitelist",
        format,
        "-codec_whitelist",
        CODECS,
        "-probesize",
        "8388608",
        "-analyzeduration",
        "5000000",
        "-max_streams",
        "64",
        "-max_probe_packets",
        "1024",
        "-f",
        format,
    ]);
    if source.container == Container::Mov {
        cmd.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
    Ok(cmd)
}

// Keep only enough diagnostic text to identify missing fd support. Drain
// everything else without echoing user-controlled strings into the caller.
pub(super) fn diagnostics(stderr: &mut impl Read) -> io::Result<()> {
    let mut prefix = Vec::new();
    stderr.by_ref().take(4096).read_to_end(&mut prefix)?;
    io::copy(stderr, &mut io::sink())?;
    if prefix.is_empty() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
    if text.contains("protocol not found") || text.contains("unknown protocol") {
        return Err(io::Error::new(
            ErrorKind::Unsupported,
            "Stream import requires FFmpeg and ffprobe built with the fd: input protocol",
        ));
    }
    Err(bad(
        "Cannot read media. Check the input for damage or unsupported codecs and ensure FFmpeg has fd: support",
    ))
}

/// Drain both pipes concurrently. Do not copy untrusted diagnostics (titles or
/// paths) into the caller's logs. Stop on timeout, write failure or excess data.
fn run(
    mut cmd: Command,
    sink: &mut (impl Write + Send),
    limit: u64,
    seconds: u64,
) -> io::Result<u64> {
    let mut child = cmd.spawn().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("Cannot run {}: {e}", cmd.get_program().to_string_lossy()),
        )
    })?;
    let out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let started = Instant::now();
    thread::scope(|scope| {
        let copy = scope.spawn(move || io::copy(&mut out.take(limit + 1), sink));
        let errors = scope.spawn(move || diagnostics(&mut err));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if started.elapsed() < Duration::from_secs(seconds) => {
                    thread::sleep(Duration::from_millis(10))
                }
                result => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(result.err().unwrap_or_else(|| ErrorKind::TimedOut.into()));
                }
            }
        };
        let status = status?;
        let bytes = copy
            .join()
            .map_err(|_| io::Error::other("FFmpeg reader failed"))??;
        errors
            .join()
            .map_err(|_| io::Error::other("FFmpeg diagnostic reader failed"))??;
        if bytes > limit {
            return Err(ErrorKind::FileTooLarge.into());
        }
        if !status.success() {
            return Err(bad(
                "Cannot read media: damaged or unsupported stream, or FFmpeg/ffprobe without fd: protocol support",
            ));
        }
        Ok(bytes)
    })
}

pub(super) fn query(
    source: &Input<'_>,
    selector: &str,
    fields: &str,
    first_packet: bool,
) -> io::Result<Vec<u8>> {
    let mut cmd = command(source, FFPROBE)?;
    if first_packet {
        cmd.args(["-read_intervals", "%+#1"]);
    }
    cmd.args([
        "-select_streams",
        selector,
        "-show_entries",
        fields,
        "-of",
        "json",
        "fd:",
    ]);
    let mut out = Vec::new();
    run(cmd, &mut out, 256 << 10, 30)?;
    Ok(out)
}

pub(super) fn mp3_padding(source: &Input<'_>, index: u32) -> io::Result<String> {
    let mut cmd = command(source, FFPROBE)?;
    super::super::mp3::query(&mut cmd, index).arg("fd:");
    let mut out = Vec::new();
    run(cmd, &mut out, 16384, 30)?;
    source.check()?;
    String::from_utf8(out).map_err(|_| bad("Invalid MP3 side data"))
}

pub(super) fn decode(
    source: &Input<'_>,
    index: u32,
    decoder: &str,
    manual: bool,
    sink: &mut std::fs::File,
    limit: u64,
) -> io::Result<u64> {
    let mut cmd = command(source, FFMPEG)?;
    if manual {
        cmd.args(["-flags2", "+skip_manual"]);
    }
    cmd.args([
        &format!("-c:{index}"),
        decoder,
        "-i",
        "fd:",
        "-map",
        &format!("0:{index}"),
        "-vn",
        "-sn",
        "-dn",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-c:a",
        "pcm_f32le",
        "-threads",
        "1",
        "-f",
        "f32le",
        "pipe:1",
    ]);
    run(cmd, sink, limit, 600)
}
