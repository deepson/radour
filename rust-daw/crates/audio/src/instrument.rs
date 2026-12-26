use super::{Pcm, amp};
use daw_lab_core::midi::Pattern;
use std::f32::consts::TAU;
/// Render off the audio thread. No cumulative timing drift when the beat has a fractional length.
pub fn mix(input: Pcm, p: &Pattern, rate: u32) -> Pcm {
    if p.notes.is_empty() && p.audible(0) && p.levels[0] == 0 {
        return input;
    }
    let gain = if !p.audible(0) {
        0.
    } else {
        amp(p.levels[0] as f32)
    };
    let mut out: Vec<_> = input.iter().map(|s| gain * s).collect();
    if !p.audible(1) || p.notes.is_empty() {
        return out.into();
    }
    let level = amp(p.levels[1] as f32);
    let at = |step: usize| step * 15 * rate as usize / p.bpm as usize;
    let mut bar = 0;
    while at(bar) < out.len() {
        for n in &p.notes {
            let start = at(bar + n.step as usize);
            if start >= out.len() {
                break;
            }
            let length = (at(1) * 9 / 10).min(out.len() - start);
            let hz = 440. * 2f32.powf((n.note as f32 - 69.) / 12.);
            let mut state = 1u32;
            for (i, s) in out[start..start + length].iter_mut().enumerate() {
                let t = i as f32 / rate as f32;
                let envelope =
                    (t * 400.).min(1.) * ((length - i) as f32 / rate as f32 * 200.).min(1.);
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = state as i32 as f32 / i32::MAX as f32;
                let note = match n.note {
                    36 => {
                        0.43 * (TAU * (51. * t + 1.6 * (1. - (-60. * t).exp()))).sin()
                            * (-23. * t).exp()
                    }
                    38 => 0.18 * (noise + 0.4 * (TAU * 183. * t).sin()) * (-28. * t).exp(),
                    42 | 46 => 0.07 * noise * ((if n.note == 42 { -80. } else { -21. }) * t).exp(),
                    _ => {
                        let a = TAU * t * hz;
                        0.14 * (a.sin() + 0.32 * (a * 2.).sin() + 0.14 * (3. * a).sin())
                            * (-9. * t).exp()
                    }
                };
                *s += note * envelope * level;
            }
        }
        bar += 16;
    }
    out.into()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solo_and_mute() {
        let mut p = Pattern::demo();
        let data: Pcm = vec![0.125; 12000].into();
        p.solo[0] = true;
        assert_eq!(mix(data.clone(), &p, 48000), data);
        p.muted[0] = true;
        assert!(mix(data, &p, 48000).iter().all(|n| *n == 0.));
    }
    #[test]
    fn audible_then_muted() {
        let input: Pcm = vec![0.; 96000].into();
        let mut p = Pattern::demo();
        let y = mix(input.clone(), &p, 48000);
        assert!(y.iter().any(|v| v.abs() > 0.3));
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 1.));
        p.muted[1] = true;
        assert_eq!(mix(input.clone(), &p, 48000), input)
    }
}
