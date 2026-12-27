// SPDX-License-Identifier: GPL-3.0-or-later
//! MIDI-09. Combine Evoral single-port exports using the session conductor.
//! No MIDI is synthesized here. Retain the output order, including CC
//! interpolation, note resolution at the right edge, and SysEx packets.
use super::smf::{Error, File, MAX_BYTES, MAX_EVENTS, Message, put_delta};

/// Times relative to the start of the export, in Ardour quarter-note ticks.
/// Tempo is microseconds per quarter and meter is numerator / denominator.
#[derive(serde::Deserialize, Debug)]
pub struct SmfMap {
    pub ticks: u64,
    pub ports: Vec<String>,
    pub tempos: Vec<[u64; 2]>,
    pub meters: Vec<[u64; 3]>,
}

enum Packet<'a> {
    Data(Message<'a>),
    Meter(u8, u8),
    Name(&'a str),
}

const SESSION: u128 = 1920;
const INVALID: Error = Error::Invalid("SMF timeline");

/// Round absolute positions once. Rounding each delta independently would
/// accumulate errors, especially for streams of interpolated controllers.
fn quantize(t: u128, division: u128, ppqn: u16) -> Result<u64, Error> {
    u64::try_from((t * u128::from(ppqn) + division / 2) / division).map_err(|_| Error::Limit)
}

impl SmfMap {
    pub fn combine(&self, files: &[Vec<u8>], format: u16, ppqn: u16) -> Result<Vec<u8>, Error> {
        if files.is_empty()
            || files.len() > 32
            || files.len() != self.ports.len()
            || format > 1
            || !(24..=32767).contains(&ppqn)
            || self.tempos.first().is_none_or(|t| t[0] != 0)
            || self.meters.first().is_none_or(|m| m[0] != 0)
        {
            return Err(INVALID);
        }
        let count = if format == 1 { files.len() + 1 } else { 1 };
        let mut tracks: Vec<Vec<(u128, Packet<'_>)>> = (0..count).map(|_| Vec::new()).collect();
        let mut budget = MAX_BYTES;
        let mut events = MAX_EVENTS;
        // The Ardour writer can use a finer resolution than the session.
        // Compare rational timestamps before reducing to the requested PPQN.
        let mut source = 0;
        for (port, bytes) in files.iter().enumerate() {
            budget = budget.checked_sub(bytes.len()).ok_or(Error::Limit)?;
            let file = File::read(bytes)?;
            if file.tracks.len() != 1 || (port > 0 && file.ppqn != source) {
                return Err(INVALID);
            }
            source = file.ppqn;
            let track = if format == 1 { port + 1 } else { 0 };
            if format == 1 {
                tracks[track].push((0, Packet::Name(&self.ports[port])));
            }
            events = events
                .checked_sub(file.tracks[0].events.len())
                .ok_or(Error::Limit)?;
            for e in &file.tracks[0].events {
                match e.msg {
                    Message::Channel(..) | Message::Raw([0xf0 | 0xf7, ..]) => {
                        tracks[track].push((u128::from(e.tick) * SESSION, Packet::Data(e.msg)));
                    }
                    // Route names and Evoral source IDs are not wire data.
                    _ => {}
                }
            }
        }
        if self.tempos.len() + self.meters.len() > events {
            return Err(Error::Limit);
        }
        let source = u128::from(source);
        let mut conductor = vec![];
        for &[t, us] in &self.tempos {
            if !(1..=0xff_ffff).contains(&us) {
                return Err(INVALID);
            }
            conductor.push((
                u128::from(t) * source,
                Packet::Data(Message::Tempo(us as u32)),
            ));
        }
        for &[t, n, d] in &self.meters {
            if !(1..=255).contains(&n) || d > 128 || !d.is_power_of_two() {
                return Err(INVALID);
            }
            conductor.push((
                u128::from(t) * source,
                Packet::Meter(n as u8, d.trailing_zeros() as u8),
            ));
        }
        conductor.append(&mut tracks[0]);
        // Stable ties keep bank selects before their program. In type 0,
        // simultaneous messages from separate ports follow the user's order.
        conductor.sort_by_key(|e| e.0);
        tracks[0] = conductor;
        let division = SESSION * source;
        let duration = u128::from(self.ticks) * source;
        let end = quantize(duration, division, ppqn)?;
        if end == 0 {
            return Err(INVALID);
        }
        let mut out = b"MThd\0\0\0\x06".to_vec();
        out.extend(format.to_be_bytes());
        out.extend((count as u16).to_be_bytes());
        out.extend(ppqn.to_be_bytes());
        for track in tracks {
            out.extend(b"MTrk");
            let pos = out.len();
            out.extend([0; 4]);
            let mut last = 0;
            for (at, msg) in track {
                if at > duration {
                    return Err(INVALID);
                }
                let tick = quantize(at, division, ppqn)?;
                put_delta(&mut out, tick - last)?;
                match msg {
                    Packet::Name(name) => {
                        out.extend([0xff, 3]);
                        put_delta(&mut out, name.len() as u64)?;
                        out.extend(name.as_bytes());
                    }
                    Packet::Data(data) => data.write(&mut out),
                    Packet::Meter(n, pow) => out.extend([0xff, 0x58, 4, n, pow, 24, 8]),
                }
                last = tick;
            }
            put_delta(&mut out, end - last)?;
            out.extend([0xff, 0x2f, 0]);
            if out.len() > MAX_BYTES {
                return Err(Error::Limit);
            }
            let size = out.len() - pos - 4;
            out[pos..pos + 4].copy_from_slice(&(size as u32).to_be_bytes());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::inspect_smf;

    fn port(events: &[u8]) -> Vec<u8> {
        let mut data = b"MThd\0\0\0\x06\0\0\0\x01\x07\x80MTrk".to_vec();
        data.extend(((events.len() + 4) as u32).to_be_bytes());
        data.extend(events);
        data.extend([0, 255, 47, 0]);
        data
    }

    fn session() -> SmfMap {
        SmfMap {
            ticks: 7680,
            ports: vec!["A".into(), "Б".into()],
            tempos: vec![[0, 500000], [1920, 600000]],
            meters: vec![[0, 4, 4], [3840, 7, 8]],
        }
    }

    #[test]
    fn separate_ports_conductor_and_running_status() {
        let a = port(&[
            0, 0xbf, 0, 1, 0, 32, 2, 0, 0xcf, 3, 0, 0x9f, 60, 55, 0x8f, 0, 0x8f, 60, 39,
        ]);
        let b = port(&[1, 0xf0, 4, 0x7d, 4, 5, 0xf7]);
        let bytes = session().combine(&[a, b], 1, 1001).unwrap();
        let info = inspect_smf(&bytes).unwrap();
        assert_eq!(
            (info.format, info.tracks, info.ppqn, info.events),
            (1, 3, 1001, 5)
        );
        assert_eq!(
            (info.tempo_us, info.tempos, info.meter, info.meters),
            (Some(500000), 2, Some((4, 4)), 2)
        );
        let f = File::read(&bytes).unwrap();
        assert!(f.tracks.iter().all(|t| t.end == 4004));
        let meta = &f.tracks[0].events;
        assert_eq!((meta[2].tick, meta[2].msg), (1001, Message::Tempo(600000)));
        assert_eq!((meta[3].tick, meta[3].msg.meter()), (2002, Some((7, 8))));
        let events = &f.tracks[1].events;
        assert_eq!(events[2].msg, Message::Channel(191, 32, 2));
        assert_eq!(
            (events[5].tick, events[5].msg),
            (1001, Message::Channel(143, 60, 39))
        );
        assert_eq!(
            f.tracks[2].events[1].msg,
            Message::Raw(&[240, 4, 0x7d, 4, 5, 247])
        );
    }

    #[test]
    fn merged_port_ties_follow_request_order_without_accumulating_drift() {
        let mut seq = vec![0, 0xb3, 1, 0];
        for i in 1..=100 {
            seq.extend([7, 1, i]);
        }
        let bytes = session()
            .combine(&[port(&seq), port(&[0, 0xc3, 42, 3, 0x93, 60, 90])], 0, 96)
            .unwrap();
        let f = File::read(&bytes).unwrap();
        let data = f.tracks[0]
            .events
            .iter()
            .filter(|e| matches!(e.msg, Message::Channel(..)))
            .collect::<Vec<_>>();
        assert_eq!(data.len(), 103);
        assert!(data[..4].iter().all(|e| e.tick == 0));
        assert_eq!(data[0].msg, Message::Channel(0xb3, 1, 0));
        assert_eq!(data[1].msg, Message::Channel(0xc3, 42, 0));
        assert_eq!(data[2].msg, Message::Channel(0x93, 60, 90));
        assert_eq!(data[3].msg, Message::Channel(0xb3, 1, 1));
        assert_eq!(data.last().unwrap().tick, 35);
    }

    #[test]
    fn reject_invalid_clocks_parts_ranges_and_meters() {
        let mut map = session();
        let mut parts = [port(&[]), port(&[])];
        for (format, ppqn) in [(0, 23), (1, 32768), (2, 480)] {
            assert!(map.combine(&parts, format, ppqn).is_err());
        }
        assert!(map.combine(&parts[..1], 0, 480).is_err());
        parts[0][13] = 1;
        assert!(map.combine(&parts, 0, 480).is_err());
        parts[0] = port(&[]);
        map.meters[1][2] = 7;
        assert!(map.combine(&parts, 0, 480).is_err());
        map.meters[1][2] = 8;
        map.ticks = 120;
        assert!(map.combine(&parts, 0, 480).is_err());
        map.ticks = u64::MAX;
        assert!(map.combine(&parts, 0, 480).is_err());
    }
}
