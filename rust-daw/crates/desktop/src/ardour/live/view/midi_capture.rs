// SPDX-License-Identifier: GPL-3.0-or-later
//! REC-04. Live notes come from MidiTrack::get_gui_feed_buffer() like
//! gtk2_ardour/midi_view.cc at 22ed8656c2533e325322ff11831448e5123e0d4b.
//! These are timeline sample positions. MIDI files and final note lengths
//! always come from Ardour. A missed preview never changes a take.
use super::*;

#[derive(Clone, Copy, Debug)]
struct Note {
    at: i64,
    end: Option<i64>,
    key: u8,
    channel: u8,
}

#[derive(Default)]
pub(super) struct Preview {
    notes: Vec<Note>,
    active: HashMap<(u8, u8), usize>,
    pass: u32,
    trimmed: usize,
}
#[derive(Clone, Copy)]
pub(super) struct Pitch {
    lo: f32,
    range: f32,
}
impl Pitch {
    pub fn y(self, key: u8, h: f32) -> (f32, f32) {
        let size = (h / self.range).clamp(1., 5.).min(h);
        let y = (h * (1. - (key as f32 - self.lo + 1.) / self.range)).clamp(0., (h - size).max(0.));
        (y, size)
    }
}
pub(super) fn header(height: f32) -> f32 {
    if height >= 34. { 14. } else { 0. }
}
impl Preview {
    pub fn pitch(&self, s: &State, id: &str) -> Pitch {
        let mut min = 127;
        let mut max = 0;
        for clip in s.music.clips.iter().filter(|c| c.track == id) {
            for n in &clip.notes {
                min = min.min(n[1]);
                max = max.max(n[1]);
            }
        }
        if s.midi_take.as_deref() == Some(id) {
            for note in &self.notes {
                min = min.min(note.key as i64);
                max = max.max(note.key as i64);
            }
        }
        if min > max {
            min = 54;
            max = 65
        }
        let width = (max - min + 3).clamp(12, 128);
        let lo = ((min + max + 1 - width) / 2).clamp(0, 128 - width);
        Pitch {
            lo: lo as f32,
            range: width as f32,
        }
    }
    pub fn append(&mut self, pass: u32, events: Vec<[i64; 4]>) {
        if self.pass != pass {
            *self = Self {
                pass,
                ..Default::default()
            }
        }
        for [at, op, key, velocity] in events {
            if !(0..128).contains(&key) || !(0..128).contains(&velocity) {
                continue;
            }
            let key = key as u8;
            let channel = (op & 15) as u8;
            let kind = op & 240;
            if kind == 0xb0 && matches!(key, 120 | 123) {
                self.active.retain(|(ch, _), index| {
                    if *ch == channel {
                        self.notes[*index].end = Some(at);
                        false
                    } else {
                        true
                    }
                });
                continue;
            }
            if !matches!(kind, 0x80 | 0x90) {
                continue;
            }
            if let Some(i) = self.active.remove(&(channel, key)) {
                self.notes[i].end = Some(at)
            }
            if kind == 0x90 && velocity > 0 {
                if self.notes.len() >= 8192 {
                    self.trimmed += 4096;
                    self.notes.drain(..4096);
                    self.active.retain(|_, i| {
                        if *i >= 4096 {
                            *i -= 4096;
                            true
                        } else {
                            false
                        }
                    });
                }
                self.active.insert((channel, key), self.notes.len());
                self.notes.push(Note {
                    at,
                    end: None,
                    key,
                    channel,
                });
            }
        }
    }
    pub fn status(&self) -> Value {
        json!({"notes":self.notes.len(),"held":self.active.len(),"pass":self.pass,"trimmed":self.trimmed,
            "recent":self.notes.iter().rev().take(16).map(|n|(n.at,n.end,n.key,n.channel)).collect::<Vec<_>>()})
    }
    pub fn draw(
        &self,
        scale: Scale,
        pitch: Pitch,
        lo: f32,
        hi: f32,
        height: f32,
    ) -> impl IntoElement {
        let rows: Vec<_> = self
            .notes
            .iter()
            .filter_map(|n| {
                let a = scale.x(n.at).max(lo);
                let b = n.end.map_or(hi, |v| scale.x(v)).min(hi);
                (a < hi && b > lo).then_some((n.key, a, (b - a).max(1. / scale.dpi)))
            })
            .collect();
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                let height = f32::from(b.size.height);
                for (note, x, width) in rows {
                    let (y, h) = pitch.y(note, height);
                    w.paint_quad(fill(
                        Bounds::new(b.origin + point(px(x), px(y)), size(px(width), px(h))),
                        rgb(0xffddd3),
                    ));
                }
            },
        )
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .top(px(header(height)))
    }
}
#[cfg(test)]
mod tests {
    use super::Preview;
    #[test]
    fn channels_retrigger_all_off_and_loop_rewind() {
        let mut p = Preview::default();
        p.append(
            1,
            vec![
                [110, 144, 63, 100],
                [117, 147, 63, 101],
                [135, 144, 63, 85],
                [160, 179, 123, 0],
            ],
        );
        assert_eq!(p.notes[0].end, Some(135));
        assert_eq!(p.notes[1].end, Some(160));
        assert_eq!(p.notes[2].end, None);
        p.append(1, vec![[177, 144, 63, 0]]);
        assert_eq!(p.notes[2].end, Some(177));
        p.append(2, vec![]);
        assert!(p.notes.is_empty());
    }
    #[test]
    fn long_preview_retains_only_recent_activity() {
        let mut p = Preview::default();
        p.append(0, (0..10000).map(|i| [i, 144, 36, 64]).collect());
        p.append(0, vec![[10000, 128, 36, 32]]);
        assert_eq!(p.notes.len(), 5904);
        assert!(p.active.is_empty());
        assert_eq!(p.notes.last().unwrap().end, Some(10000));
    }
}
