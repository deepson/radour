//! Offline mono preview and independent multichannel PCM routing.
pub mod automation;
pub mod ballistics;
pub mod capture;
pub mod device;
pub mod fader;
mod instrument;
#[cfg(unix)]
pub mod library;
pub mod loudness;
pub mod media;
pub mod panner;
pub mod read_ahead;
pub mod region;
pub mod routing;
pub mod spectrum;
pub mod wave;
use daw_lab_core::{Edit, Param, Span};
use std::sync::Arc;
pub type Pcm = Arc<[f32]>;
pub fn amp(db: f32) -> f32 {
    10.0_f32.powf(db / 20.)
}

pub fn weight(s: &Span, frame: u64, rate: u32) -> f32 {
    if frame < s.start || frame >= s.end {
        return 0.;
    }
    let ramp = ((s.end - s.start) / 2).min((rate / 100) as u64).max(1);
    ((frame - s.start).min(s.end - frame).min(ramp) as f32) / (ramp as f32)
}
/// Render edited spans only. Overlaps add in decibels with per-stage limits.
fn bake(input: &Pcm, rate: u32, edit: &Edit) -> Pcm {
    if edit.bypass || edit.spans.is_empty() {
        return input.clone();
    }
    let mut out = input.to_vec();
    let mut db = vec![0f32; input.len()];
    for param in [Param::Gain, Param::Drive] {
        db.fill(0.);
        for s in edit.spans.iter().filter(|s| s.param == param) {
            for i in s.start..s.end.min(input.len() as u64) {
                db[i as usize] += weight(s, i, rate) * s.db as f32;
            }
        }
        for (x, d) in out.iter_mut().zip(&db) {
            if *d == 0. {
                continue;
            }
            let a = amp(d.clamp(-48., 12.));
            match param {
                Param::Gain => *x *= a,
                Param::Drive => {
                    // No change at zero drive, continuous ramps at the clip boundary.
                    let mix = (d / 12.).clamp(0., 1.);
                    *x += mix * ((a * *x).tanh() / a - *x);
                }
            }
        }
    }
    out.into()
}
#[derive(Clone)]
pub struct Rendered {
    pub samples: Pcm,
    pub peaks: Pcm,
    pub source_peaks: Pcm,
    pub hit: bool,
}
#[derive(Default)]
pub struct Cache {
    entries: Vec<(String, Rendered)>,
}
impl Cache {
    /// Scoped to one verified PCM source. Two recent revisions bound memory consumption.
    pub fn render(&mut self, source: &Pcm, id: &str, rate: u32, edit: &Edit) -> Rendered {
        let key = edit.prefix_key(id, rate).to_hex().to_string();
        if let Some(i) = self.entries.iter().position(|(k, _)| *k == key) {
            let mut item = self.entries.remove(i);
            item.1.hit = true;
            let out = item.1.clone();
            self.entries.push(item);
            return out;
        }
        let processed = bake(source, rate, edit);
        let envelope = |samples: &Pcm| -> Pcm {
            samples
                .chunks(samples.len().div_ceil(1600).max(1))
                .map(|w| w.iter().map(|x| x.abs()).fold(0., f32::max))
                .collect::<Vec<_>>()
                .into()
        };
        let source_peaks = envelope(&processed);
        let samples = instrument::mix(processed, &edit.pattern, rate);
        let peaks = envelope(&samples);
        let out = Rendered {
            source_peaks,
            samples,
            peaks,
            hit: false,
        };
        if self.entries.len() >= 2 {
            self.entries.remove(0);
        }
        self.entries.push((key, out.clone()));
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use daw_lab_core::Cue;
    #[test]
    fn render_gain_has_guards() {
        let src: Pcm = vec![0.25; 10000].into();
        let mut e = Edit::default();
        e.adjust(
            &Cue {
                start: 100,
                end: 5100,
                text: String::new(),
            },
            Param::Gain,
            6,
        );
        let dst = bake(&src, 48000, &e);
        assert!(dst[100] == src[100] && dst[5100] == src[5100] && dst[101] > src[101]);
        assert!((dst[1000] - 0.25 * amp(6.)).abs() < 1e-6);
    }
    #[test]
    fn rename_hits_cache_but_automation_misses() {
        let mut c = Cache::default();
        let src: Pcm = vec![0.5; 5000].into();
        let mut e = Edit::default();
        assert!(!c.render(&src, "x", 48000, &e).hit);
        e.labels[0] = "Метка".into();
        e.output_db = -6;
        assert!(c.render(&src, "x", 48000, &e).hit);
        e.adjust(
            &Cue {
                start: 0,
                end: 5000,
                text: "".into(),
            },
            Param::Drive,
            6,
        );
        let processed = c.render(&src, "x", 48000, &e);
        assert!(!processed.hit && processed.samples[2000] < 0.5);
        e.bypass = true;
        assert_eq!(c.render(&src, "x", 48000, &e).samples, src);
    }
}
