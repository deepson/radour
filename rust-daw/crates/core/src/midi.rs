//! One-bar sketch and offline, multitrack piano-roll editor for metrical SMF.
mod exchange;
mod roll;
mod smf;
pub use exchange::SmfMap;
use midly::{
    Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind as Kind,
};
pub use roll::{Edit, Grid, Lane, NoteId, PianoRoll, RollNote, Tempo, TempoMap, Velocity};
use serde::{Deserialize, Serialize};
pub use smf::Error;

/// Validate the complete file with our strict reader before libardour writes
/// any sources. No event rewriting or tempo changes happen during inspection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SmfInfo {
    pub format: u16,
    pub tracks: usize,
    pub channels: u16,
    pub parts: usize,
    pub split_parts: usize,
    pub events: usize,
    pub tempo_us: Option<u32>,
    pub tempos: usize,
    pub meter: Option<(u8, u8)>,
    pub meters: usize,
    pub ppqn: u16,
    pub ticks: u64,
}

pub fn inspect_smf(bytes: &[u8]) -> Result<SmfInfo, Error> {
    let file = smf::File::read(bytes)?;
    let mut info = SmfInfo {
        format: file.format,
        tracks: file.tracks.len(),
        ppqn: file.ppqn,
        channels: 0,
        parts: 0,
        split_parts: 0,
        events: 0,
        tempo_us: None,
        tempos: 0,
        meter: None,
        meters: 0,
        ticks: 0,
    };
    for track in file.tracks {
        info.ticks = info.ticks.max(track.end);
        let mut channels = 0u16;
        for event in track.events {
            match event.msg {
                smf::Message::Channel(status, _, _) => {
                    channels |= 1 << (status & 15);
                    info.events += 1;
                }
                smf::Message::Tempo(us) => {
                    info.tempo_us.get_or_insert(us);
                    info.tempos += 1;
                }
                other => {
                    if let Some(signature) = other.meter() {
                        info.meter.get_or_insert(signature);
                        info.meters += 1;
                    }
                }
            }
        }
        if channels != 0 {
            info.parts += 1;
            info.split_parts += channels.count_ones() as usize;
            info.channels |= channels;
        }
    }
    Ok(info)
}

#[cfg(test)]
mod import_tests {
    use super::*;
    #[test]
    fn inspect_metrical_midi_before_staging() {
        let bytes=b"MThd\0\0\0\x06\0\x01\0\x02\x01\xe0MTrk\0\0\0\x0b\0\xffQ\x03\x09\x27\xC0\0\xff\x2f\0MTrk\0\0\0\x0d\0\x9f<d\x81\x70\xb1\x01\x40\0\xff\x2f\0";
        let info = inspect_smf(bytes).unwrap();
        assert_eq!(
            (
                info.format,
                info.ppqn,
                info.tracks,
                info.parts,
                info.split_parts
            ),
            (1, 480, 2, 1, 2)
        );
        assert_eq!(
            (info.channels, info.events, info.tempo_us, info.ticks),
            (0x8002, 2, Some(600000), 240)
        );
        for n in 0..bytes.len() {
            assert!(inspect_smf(&bytes[..n]).is_err());
        }
        let mut bad = bytes.to_vec();
        bad[12] = 0xe8;
        assert!(inspect_smf(&bad).is_err());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Note {
    pub step: u8,
    pub note: u8,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub bpm: u16,
    pub notes: Vec<Note>,
    pub levels: [i16; 2],
    #[serde(default)]
    pub solo: [bool; 2],
    pub muted: [bool; 2],
}
impl Default for Pattern {
    fn default() -> Self {
        Self {
            bpm: 120,
            notes: vec![],
            levels: [0, 0],
            solo: [false, false],
            muted: [false, false],
        }
    }
}
impl Pattern {
    pub fn demo() -> Self {
        let mut p = Self::default();
        for (step, note) in [
            (0, 60),
            (2, 67),
            (3, 63),
            (6, 70),
            (8, 67),
            (10, 63),
            (12, 65),
            (15, 62),
            (0, 36),
            (5, 36),
            (8, 36),
            (4, 38),
            (12, 38),
            (2, 42),
            (6, 42),
            (10, 42),
            (14, 46),
        ] {
            p.toggle(step, note)
        }
        p
    }
    pub fn valid(&self) -> bool {
        (40..=240).contains(&self.bpm)
            && self.notes.len() <= 16 * 49
            && self
                .notes
                .iter()
                .all(|n| n.step < 16 && (36..=84).contains(&n.note))
            && self.notes.windows(2).all(|n| n[0] < n[1])
            && self.levels.iter().all(|db| (-48..=6).contains(db))
    }
    pub fn toggle(&mut self, step: u8, note: u8) {
        if step >= 16 || !(36..=84).contains(&note) {
            return;
        }
        let n = Note { step, note };
        match self.notes.binary_search(&n) {
            Ok(i) => {
                self.notes.remove(i);
            }
            Err(i) => self.notes.insert(i, n),
        }
    }
    pub fn audible(&self, i: usize) -> bool {
        !self.muted[i] && (!self.solo.contains(&true) || self.solo[i])
    }
    pub fn step(&self, frame: u64, rate: u32) -> u8 {
        ((u128::from(frame) * self.bpm as u128 / (15 * rate.max(1) as u128)) % 16) as u8
    }
    pub fn smf(&self) -> Result<Vec<u8>, String> {
        if !self.valid() {
            return Err("Паттерн повреждён".into());
        }
        let mut song = Smf::new(Header::new(
            Format::SingleTrack,
            Timing::Metrical(480.into()),
        ));
        let mut events = vec![(
            0u32,
            Kind::Meta(MetaMessage::Tempo((60_000_000 / self.bpm as u32).into())),
        )];
        for n in &self.notes {
            let t = u32::from(n.step) * 120;
            let key = n.note.into();
            let channel = if matches!(n.note, 36 | 38 | 42 | 46) {
                9
            } else {
                0
            }
            .into();
            events.push((
                t,
                Kind::Midi {
                    channel,
                    message: MidiMessage::NoteOn {
                        key,
                        vel: 96.into(),
                    },
                },
            ));
            events.push((
                t + 108,
                Kind::Midi {
                    channel,
                    message: MidiMessage::NoteOff { key, vel: 0.into() },
                },
            ));
        }
        events.push((1920, Kind::Meta(MetaMessage::EndOfTrack)));
        events.sort_by_key(|e| e.0);
        let mut prev = 0;
        song.tracks.push(
            events
                .into_iter()
                .map(|(pos, kind)| {
                    let delta = (pos - prev).into();
                    prev = pos;
                    TrackEvent { delta, kind }
                })
                .collect(),
        );
        let mut out = Vec::new();
        song.write(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_and_loop() {
        let p = Pattern::demo();
        let data = p.smf().unwrap();
        let s = Smf::parse(&data).unwrap();
        assert_eq!(s.tracks[0].len(), 2 + 2 * p.notes.len());
        assert_eq!(
            s.tracks[0].iter().map(|e| e.delta.as_int()).sum::<u32>(),
            1920
        );
        assert_eq!(p.step(96000, 48000), 0);
        assert_eq!(p.step(95999, 48000), 15)
    }
    #[test]
    fn reversible() {
        let mut p = Pattern::default();
        for _ in 0..2 {
            p.toggle(15, 84)
        }
        assert_eq!(p, Pattern::default());
        p.toggle(16, 60);
        assert!(p.notes.is_empty())
    }
}
