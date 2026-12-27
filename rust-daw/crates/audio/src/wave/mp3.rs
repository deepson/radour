// SPDX-License-Identifier: GPL-3.0-or-later
//! Some FFprobe builds report the complete MP3 packet span in duration_ts,
//! others report playable PCM. Only query packet padding for a discrepancy.
//! Keep the payload bounded even for long files, with no per-packet JSON.
use std::io;
use std::process::Command;

pub(super) fn query(cmd: &mut Command, index: u32) -> &mut Command {
    cmd.args([
        "-select_streams",
        &index.to_string(),
        "-count_packets",
        "-show_entries",
        "packet_side_data=skip_samples,discard_padding:stream=nb_read_packets",
        "-of",
        "default=noprint_wrappers=1",
    ])
}

pub(super) fn check(text: &str, rate: u32, padded: u64, skip: u64, decoded: u64) -> io::Result<()> {
    let bad = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "MP3 duration disagrees with packet count or gapless trim",
        )
    };
    let (mut leading, mut trailing, mut packets) = (None, None, None);
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or_else(bad)?;
        let value = value.parse::<u64>().map_err(|_| bad())?;
        let field = match key {
            "skip_samples" | "discard_padding" if value == 0 => continue,
            "skip_samples" => &mut leading,
            "discard_padding" => &mut trailing,
            "nb_read_packets" => &mut packets,
            _ => return Err(bad()),
        };
        if field.replace(value).is_some() {
            return Err(bad());
        }
    }
    // MPEG-1 Layer III uses 1152 samples per packet, MPEG-2/2.5 uses 576.
    let period = if rate >= 32000 { 1152 } else { 576 };
    if skip == 0
        || leading != Some(skip)
        || decoded == 0
        || packets.and_then(|n| n.checked_mul(period)) != Some(padded)
        || padded
            .checked_sub(skip)
            .and_then(|n| n.checked_sub(trailing.unwrap_or(0)))
            != Some(decoded)
    {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_duration_requires_both_packet_count_and_exact_pcm() {
        let text = "skip_samples=1105\ndiscard_padding=0\nskip_samples=0\ndiscard_padding=559\nnb_read_packets=5\n";
        check(text, 48000, 5760, 1105, 4096).unwrap();
        for n in [0, 4095, 4097, 5760] {
            assert!(check(text, 48000, 5760, 1105, n).is_err());
        }
        for altered in [
            text.replace("559", "0"),
            text.replace("1105", "1104"),
            text.replace("packets=5", "packets=4"),
            text.repeat(2),
        ] {
            assert!(check(&altered, 48000, 5760, 1105, 4096).is_err());
        }
    }
}
