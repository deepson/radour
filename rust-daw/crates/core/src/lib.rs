//! Deterministic timeline and edit model. No UI, device or clock dependencies.
use serde::{Deserialize, Serialize};
pub mod ardour;
pub mod midi;
pub mod pins;
pub mod review;
pub mod subtitles;
pub type Frame = u64;

pub fn frame_at_ms(ms: u64, rate: u32) -> Frame {
    ((u128::from(ms) * u128::from(rate) + 500) / 1000).min(u64::MAX as u128) as u64
}
/// Presentation frame at or before the audio cursor. PTS are sorted in presentation order.
pub fn video_index(pts_us: &[i64], frame: Frame, rate: u32, offset_us: i64) -> Option<usize> {
    if rate == 0 {
        return None;
    }
    let time = i128::from(frame) * 1_000_000 / i128::from(rate) - i128::from(offset_us);
    pts_us
        .partition_point(|p| i128::from(*p) <= time)
        .checked_sub(1)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub start: Frame,
    pub end: Frame,
    pub text: String,
}
impl Cue {
    pub fn contains(&self, t: Frame) -> bool {
        self.start <= t && t < self.end
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Param {
    Gain,
    Drive,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: Frame,
    pub end: Frame,
    pub param: Param,
    pub db: i16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    #[serde(default)]
    pub pattern: midi::Pattern,
    pub spans: Vec<Span>,
    pub labels: [String; 2],
    pub bypass: bool,
    pub output_db: i16,
}
impl Default for Edit {
    fn default() -> Self {
        Self {
            spans: vec![],
            pattern: Default::default(),
            labels: ["Усиление".into(), "Насыщение".into()],
            bypass: false,
            output_db: 0,
        }
    }
}
impl Edit {
    pub fn adjust(&mut self, c: &Cue, param: Param, delta: i16) {
        let key = |s: &Span| s.start == c.start && s.end == c.end && s.param == param;
        let old = self
            .spans
            .iter()
            .find(|s| key(s))
            .map(|s| s.db)
            .unwrap_or(0);
        let db = old
            .saturating_add(delta)
            .clamp(if param == Param::Gain { -24 } else { 0 }, 12);
        self.spans.retain(|s| !key(s));
        if db != 0 && c.start < c.end {
            self.spans.push(Span {
                start: c.start,
                end: c.end,
                db,
                param,
            })
        }
    }
    pub fn local_db(&self, c: &Cue, p: Param) -> i16 {
        self.spans
            .iter()
            .find(|s| s.param == p && s.start == c.start && s.end == c.end)
            .map_or(0, |s| s.db)
    }
    pub fn valid(&self, len: Frame) -> bool {
        self.pattern.valid()
            && (-48..=6).contains(&self.output_db)
            && self
                .labels
                .iter()
                .all(|l| !l.trim().is_empty() && l.chars().count() <= 64)
            && self.spans.len() <= 10_000
            && self.spans.iter().all(|s| {
                s.start < s.end
                    && s.end <= len
                    && s.db <= 12
                    && s.db >= if s.param == Param::Gain { -24 } else { 0 }
            })
    }
    /// Audio-only key. A label, zoom or downstream fader cannot invalidate the DSP prefix.
    pub fn prefix_key(&self, pcm_id: &str, rate: u32) -> blake3::Hash {
        let mut h = blake3::Hasher::new();
        h.update(b"daw-lab/gain-tanh/v1\0");
        h.update(pcm_id.as_bytes());
        h.update(&rate.to_le_bytes());
        h.update(&serde_json::to_vec(&self.pattern).unwrap());
        h.update(&[self.bypass as u8]);
        if !self.bypass {
            for s in &self.spans {
                h.update(&s.start.to_le_bytes());
                h.update(&s.end.to_le_bytes());
                h.update(&[match s.param {
                    Param::Gain => 0,
                    Param::Drive => 1,
                }]);
                h.update(&s.db.to_le_bytes());
            }
        }
        h.finalize()
    }
}
pub fn pcm_id(samples: &[f32]) -> String {
    let mut h = blake3::Hasher::new();
    for chunk in samples.chunks(1024) {
        let mut b = [0; 4096];
        for (s, d) in chunk.iter().zip(b.as_chunks_mut::<4>().0.iter_mut()) {
            d.copy_from_slice(&s.to_le_bytes())
        }
        h.update(&b[..chunk.len() * 4]);
    }
    h.finalize().to_hex().to_string()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub pcm: String,
    pub rate: u32,
    pub frames: Frame,
    pub cues: Vec<Cue>,
    pub edit: Edit,
}
impl Project {
    pub fn from_json(text: &str, pcm: &str, rate: u32, len: Frame) -> Result<Self, String> {
        let p: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if p.version != 1 || p.pcm != pcm || p.frames != len || p.rate != rate || rate == 0 {
            return Err("Версия или аудиоисточник не совпадает".into());
        }
        if !p.edit.valid(len)
            || p.cues.is_empty()
            || p.cues.len() > 10000
            || !p.cues.iter().all(|s| s.start < s.end && s.end <= len)
            || !p.cues.windows(2).all(|c| c[0].start <= c[1].start)
        {
            return Err("Некорректная геометрия проекта".into());
        }
        Ok(p)
    }
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serializable fields")
    }
}
#[derive(Default)]
pub struct History {
    past: std::collections::VecDeque<Edit>,
    future: Vec<Edit>,
}
impl History {
    pub fn apply(&mut self, edit: &mut Edit, change: impl FnOnce(&mut Edit)) {
        let prev = edit.clone();
        change(edit);
        if *edit != prev {
            if self.past.len() >= 64 {
                self.past.pop_front();
            }
            self.past.push_back(prev);
            self.future.clear();
        }
    }
    pub fn undo(&mut self, edit: &mut Edit) {
        if let Some(prev) = self.past.pop_back() {
            self.future.push(std::mem::replace(edit, prev))
        }
    }
    pub fn redo(&mut self, edit: &mut Edit) {
        if let Some(next) = self.future.pop() {
            self.past.push_back(std::mem::replace(edit, next))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn cue() -> Cue {
        Cue {
            start: 1,
            end: 10,
            text: "Да".into(),
        }
    }
    #[test]
    fn rational_vfr() {
        let pts = [-40000, 0, 41708, 85600, 100000];
        assert_eq!(video_index(&pts, 2001, 48000, 0), Some(1));
        assert_eq!(video_index(&pts, 2002, 48000, 0), Some(2));
        assert_eq!(video_index(&pts, 0, 48000, 50000), None);
        assert_eq!(video_index(&pts, 4800, 48000, 0), Some(4));
        assert_eq!(frame_at_ms(3_600_000, 44100), 158760000);
    }
    #[test]
    fn history_forks() {
        let mut e = Edit::default();
        let mut h = History::default();
        h.apply(&mut e, |e| e.adjust(&cue(), Param::Gain, 3));
        h.undo(&mut e);
        assert!(e.spans.is_empty());
        h.redo(&mut e);
        assert_eq!(e.spans[0].db, 3);
        h.undo(&mut e);
        h.apply(&mut e, |e| e.bypass = true);
        h.redo(&mut e);
        assert!(e.spans.is_empty() && e.bypass)
    }
    #[test]
    fn key_dependencies() {
        let mut e = Edit::default();
        let k = e.prefix_key("a", 48000);
        e.output_db = 3;
        e.labels[1] = "Тепло".into();
        assert_eq!(e.prefix_key("a", 48000), k);
        e.adjust(&cue(), Param::Drive, 2);
        assert_ne!(e.prefix_key("a", 48000), k);
        assert_ne!(e.prefix_key("b", 48000), e.prefix_key("a", 48000));
        assert_ne!(e.prefix_key("a", 44100), e.prefix_key("a", 48000))
    }
    #[test]
    fn identity_checked() {
        let p = Project {
            version: 1,
            rate: 48000,
            frames: 25,
            pcm: "abc".into(),
            cues: vec![cue()],
            edit: Edit::default(),
        };
        assert!(Project::from_json(&p.json(), "abc", 48000, 25).is_ok());
        assert!(Project::from_json(&p.json(), "other", 48000, 25).is_err());
    }
}
