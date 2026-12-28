// SPDX-License-Identifier: GPL-3.0-or-later
//! Convert the selected local SMF to two sets of channel messages for the
//! starter session. Do not send SysEx or device setup to a live MIDI port.
use daw_lab_audio::media::Result;
use daw_lab_core::midi::PianoRoll;
use serde_json::{Value, json};
use std::path::Path;

pub fn dump(input: &Path) -> Result<()> {
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return Err(crate::tr("Для импорта выберите MIDI-файл до 4 МиБ").into());
    }
    let bytes = std::fs::read(input)?;
    serde_json::to_writer(std::io::stdout().lock(), &convert(&bytes)?)?;
    Ok(())
}

fn convert(bytes: &[u8]) -> Result<Value> {
    let midi = PianoRoll::read(bytes)?;
    let scale = |tick: u64| (tick * 1920 + u64::from(midi.ppqn()) / 2) / u64::from(midi.ppqn());
    let mut keys = vec![];
    let mut drums = vec![];
    let mut end = 0;
    let mut signature = None;
    let mut unsupported = false;
    let mut dropped = 0usize;
    midi.visit_events(|_, tick, msg| {
        let at = scale(tick);
        end = end.max(at);
        match msg {
            [0xff, 0x58, 4, n, d, _, _] if (1..=16).contains(n) && *d <= 5 => {
                if signature.is_some_and(|s| s != (*n, 1u32 << d))
                    || (signature.is_none() && tick != 0)
                {
                    unsupported = true;
                }
                signature = Some((*n, 1u32 << d));
            }
            [0xff, 0x58, ..] => unsupported = true,
            [0xff, ..] => {}
            [status, ..] if (0x80..0xf0).contains(status) => {
                if keys.len() + drums.len() >= 40000 {
                    unsupported = true;
                    return;
                }
                let lane = if status & 15 == 9 {
                    &mut drums
                } else {
                    &mut keys
                };
                lane.push((at, msg.to_vec()));
            }
            _ => dropped += 1,
        }
    });
    let tempos: Vec<_> = midi
        .tempo_map()
        .points()
        .map(|t| (scale(t.tick), t.micros_per_quarter))
        .collect();
    if unsupported
        || end > 100_000_000
        || tempos.len() > 1024
        || tempos
            .iter()
            .any(|&(t, us)| t % 1920 != 0 || !(100_000..=6_000_000).contains(&us))
    {
        return Err(crate::tr("Файл выходит за пределы шаблона. Для сложной карты размера и темпа откройте импорт в полном редакторе").into());
    }
    for n in midi.notes().values() {
        if scale(n.start) == scale(n.start + n.length) {
            return Err(crate::tr("После перевода в 1920 PPQN нота стала бы нулевой длины").into());
        }
    }
    if midi.notes().is_empty() {
        return Err(crate::tr("В файле нет пар MIDI-нот").into());
    }
    keys.sort_by_key(|e| e.0);
    drums.sort_by_key(|e| e.0);
    Ok(
        json!({"keys":keys,"drums":drums,"end":end,"tempos":tempos,"meter":signature.unwrap_or((4,4)),"skipped":dropped}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_drums_preserve_cc_and_timing() {
        let mut file = b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0".to_vec();
        for track in [
            &b"\0\x90\x3c\x60\x83\x60\x80\x3c\x40\0\xff\x2f\0"[..],
            &b"\0\xb9\x01\x33\0\x99\x24\x60\x81\x70\x89\x24\0\0\xff\x2f\0"[..],
        ] {
            file.extend(b"MTrk");
            file.extend((track.len() as u32).to_be_bytes());
            file.extend(track);
        }
        let info = convert(&file).unwrap();
        assert_eq!(info["keys"][1][0], 1920);
        assert_eq!(info["drums"][0], json!([0, [185, 1, 51]]));
        assert_eq!(info["drums"][2][0], 960);
        assert_eq!(info["tempos"], json!([[0, 500000]]));
        assert!(convert(&file[..file.len() - 2]).is_err());
    }
}
