// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Probe, Stream, bad, local::Input, process};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io;

#[derive(Deserialize)]
struct Tracks {
    streams: Vec<Track>,
    format: Format,
}
#[derive(Deserialize)]
struct Format {
    format_name: String,
}
#[derive(Deserialize)]
struct Track {
    index: u32,
    codec_name: String,
    sample_rate: String,
    channels: u16,
    time_base: String,
    start_pts: Option<i64>,
    duration_ts: Option<u64>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
    disposition: Disposition,
}
#[derive(Deserialize)]
struct Disposition {
    default: u8,
}

fn tag(tags: &BTreeMap<String, String>, key: &str) -> Option<String> {
    let value = tags
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))?
        .1
        .trim();
    if value.is_empty()
        || value.len() > 1024
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    Some(value.to_owned())
}

fn invalid_track() -> io::Error {
    bad("Missing or invalid media stream information")
}

fn decoder(codec: &str) -> Option<String> {
    let value = match codec {
        "mp3" => "mp3float",
        "aac" | "alac" | "ac3" | "eac3" | "flac" | "opus" | "vorbis" | "pcm_s16le"
        | "pcm_s24le" | "pcm_s32le" | "pcm_f32le" | "pcm_s16be" | "pcm_s24be" | "pcm_s32be"
        | "pcm_f32be" => codec,
        _ => return None,
    };
    Some(value.to_owned())
}

impl Track {
    fn stream(self) -> io::Result<Stream> {
        let rate = self
            .sample_rate
            .parse::<u32>()
            .map_err(|_| invalid_track())?;
        if !(8000..=384000).contains(&rate) || !(1..=64).contains(&self.channels) {
            return Err(invalid_track());
        }
        let (num, den) = self.time_base.split_once('/').ok_or_else(invalid_track)?;
        let parse = |s: &str| {
            s.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(invalid_track)
        };
        let (num, den) = (u128::from(parse(num)?), u128::from(parse(den)?));
        let convert = |ticks: u64| {
            let count = (u128::from(ticks) * num * u128::from(rate) + den / 2) / den;
            u64::try_from(count).map_err(|_| invalid_track())
        };
        let duration_frames = self.duration_ts.map(convert).transpose()?;
        let start_frames = self
            .start_pts
            .map(|pts| {
                let frames = i128::from(convert(pts.unsigned_abs())?) * i128::from(pts.signum());
                i64::try_from(frames).map_err(|_| invalid_track())
            })
            .transpose()?;
        let language = tag(&self.tags, "language").filter(|s| s != "und");
        let title = tag(&self.tags, "title").or_else(|| {
            tag(&self.tags, "handler_name")
                .filter(|s| !matches!(s.as_str(), "SoundHandler" | "AudioHandler"))
        });
        Ok(Stream {
            index: self.index,
            language,
            title,
            is_default: self.disposition.default != 0,
            decoder: decoder(&self.codec_name),
            codec: self.codec_name,
            rate,
            channels: self.channels,
            time_base: self.time_base,
            start_pts: self.start_pts,
            duration_ts: self.duration_ts,
            start_frames,
            duration_frames,
        })
    }
}

pub(super) fn tracks(input: &Input<'_>) -> io::Result<Probe> {
    let bytes = process::query(
        input,
        "a",
        concat!(
            "stream=index,codec_name,sample_rate,channels,time_base,start_pts,duration_ts:",
            "stream_tags=language,title,handler_name:stream_disposition=default:format=format_name"
        ),
        false,
    )?;
    let tracks: Tracks = serde_json::from_slice(&bytes).map_err(|_| invalid_track())?;
    if tracks.streams.is_empty() {
        return Err(bad("No audio streams in this media file"));
    }
    let container = tracks.format.format_name;
    if !container
        .split(',')
        .any(|name| name == input.container.demuxer())
    {
        return Err(invalid_track());
    }
    let mut streams = Vec::new();
    for track in tracks.streams {
        if streams.iter().any(|s: &Stream| s.index == track.index) {
            return Err(invalid_track());
        }
        streams.push(track.stream()?);
    }
    input.check()?;
    Ok(Probe { container, streams })
}

#[derive(Deserialize)]
struct Packets {
    packets: Vec<Packet>,
}
#[derive(Deserialize)]
struct Packet {
    stream_index: u32,
    duration: Option<u64>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}
#[derive(Deserialize)]
struct SideData {
    skip_samples: Option<u64>,
}

pub(super) fn priming(input: &Input<'_>, stream: &Stream) -> io::Result<(u64, bool)> {
    let index = stream.index;
    let bytes = process::query(
        input,
        &index.to_string(),
        "packet=stream_index,duration:packet_side_data=skip_samples",
        true,
    )?;
    let data: Packets = serde_json::from_slice(&bytes).map_err(|_| invalid_track())?;
    let packet = data
        .packets
        .first()
        .filter(|p| p.stream_index == index)
        .ok_or_else(invalid_track)?;
    let skip = packet
        .side_data_list
        .iter()
        .find_map(|s| s.skip_samples)
        .unwrap_or(0);
    // Vorbis overlap is implicit. With skip_manual the first packet's
    // duration is the priming region, for both single- and multi-page Ogg.
    if input.container == super::Container::Ogg
        && stream.codec == "vorbis"
        && stream.duration_frames.is_some()
        && skip == 0
    {
        if stream.time_base != format!("1/{}", stream.rate) {
            return Err(invalid_track());
        }
        let overlap = packet
            .duration
            .filter(|n| (1..=8192).contains(n))
            .ok_or_else(invalid_track)?;
        return Ok((overlap, true));
    }
    Ok((skip, false))
}
