// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline equivalent of the path from AudioTrack::export_stuff to
//! Delivery::run. Use separate stages: folding trim into gain changes the PCM.
//! There is no input monitoring, graph traversal or live processor state.
use super::{
    DiskPlaylist, File, PAGE, Result,
    strip::{self, Envelope, Levels, Pan, PanLevels, Strip},
};
use daw_lab_audio::{
    automation::{Curve, PreparedCurve},
    fader::Fader,
    panner::{PanMode, Panner, copy_to_outputs},
};

struct Plane {
    curve: PreparedCurve,
    work: Vec<f32>,
}

impl Plane {
    fn new(env: Envelope, upper: f64, default: f32, local: bool) -> Result<Self> {
        let c = Curve {
            points: env.ticks,
            knots: vec![],
            mode: env.mode,
            upper,
        };
        let curve = if local && c.mode == "spline" {
            PreparedCurve::new_local_spline(&c, 1, default)?
        } else {
            PreparedCurve::new(&c, 1, default)?
        };
        Ok(Self {
            curve,
            work: vec![0.; PAGE],
        })
    }

    fn block(&mut self, at: i64, unit: i64, n: usize) -> Result<&[f32]> {
        // libardour evaluates a whole export quantum, including the last
        // short block. Resizing the vector to the remaining length would
        // move the final knot and change smoothed gain after a seek.
        let overflow = "Слишком поздняя позиция автоматизации";
        let start = at.checked_mul(unit).ok_or(overflow)?;
        let end = at
            .checked_add(PAGE as i64)
            .and_then(|v| v.checked_mul(unit))
            .ok_or(overflow)?;
        self.curve.fill(start, end, &mut self.work)?;
        Ok(&self.work[..n])
    }
}

struct Level {
    manual: f32,
    bounds: (f32, f32),
    fader: Fader<true>,
    curve: Option<Plane>,
}

impl Level {
    fn new(
        rate: u32,
        manual: f32,
        envelope: Option<Envelope>,
        trim: bool,
        local: bool,
    ) -> Result<Self> {
        let bounds = strip::level_bounds(trim);
        let curve = envelope
            .map(|v| Plane::new(v, f64::from(bounds.1), 1., local))
            .transpose()?;
        Ok(Self {
            manual,
            bounds,
            curve,
            fader: Fader::new(rate, manual)?.with_ftz_daz(),
        })
    }

    fn run(&mut self, data: &mut [&mut [f32]], at: i64, unit: i64) -> Result<()> {
        if let Some(curve) = &mut self.curve {
            let block = curve.block(at, unit, data[0].len())?;
            // An absolute-coordinate cubic can overflow its descriptor
            // on short segments far from zero. Never silently clamp a
            // corrupt coefficient or send it to the output file.
            let (lo, hi) = self.bounds;
            if let Some(i) = block.iter().position(|v| !(lo..=hi).contains(v)) {
                return Err(format!("Уровень автоматизации вне диапазона {lo}…{hi} в отсчёте {}. Для Curved попробуйте --local-spline",at+i as i64).into());
            }
            self.fader.process_automated(data, at, block)?;
        } else {
            self.fader.process(data, self.manual)?;
        }
        Ok(())
    }
}

pub(super) struct Delivery {
    strip: Strip,
    trim: Level,
    gain: Level,
    unit: i64,
    position: Option<Plane>,
    width: Option<Plane>,
    pan: Option<Panner>,
    inputs: [Vec<f32>; 2],
    outputs: [Vec<f32>; 2],
}

impl Delivery {
    pub(super) fn from_state(
        (strip, levels, pan): (Strip, Levels, PanLevels),
        rate: u32,
        clock: u64,
        local: bool,
    ) -> Result<Self> {
        if rate == 0 || clock == 0 || !clock.is_multiple_of(u64::from(rate)) {
            return Err("Нужна целая шкала superclock для уровня дорожки".into());
        }
        Self::configure(
            strip,
            levels,
            pan,
            rate,
            (clock / u64::from(rate)).try_into()?,
            local,
        )
    }

    #[cfg(test)]
    fn new(strip: Strip, rate: u32) -> Result<Self> {
        Self::prepare(
            strip,
            Levels {
                trim: None,
                gain: None,
            },
            rate,
            5880,
        )
    }

    #[cfg(test)]
    fn prepare(strip: Strip, levels: Levels, rate: u32, unit: i64) -> Result<Self> {
        Self::configure(strip, levels, PanLevels::default(), rate, unit, false)
    }

    fn configure(
        strip: Strip,
        levels: Levels,
        automated: PanLevels,
        rate: u32,
        unit: i64,
        local: bool,
    ) -> Result<Self> {
        if automated.position.is_some() && strip.pan == Pan::Bypass
            || automated.width.is_some()
                != (automated.position.is_some() && strip.pan == Pan::Stereo)
        {
            return Err("Неоднозначная автоматизация панорамы".into());
        }
        let mode = match strip.pan {
            Pan::Mono => Some(PanMode::Mono),
            Pan::Balance => Some(PanMode::Balance),
            Pan::Stereo => Some(PanMode::Stereo),
            Pan::Bypass => None,
        };
        if !(1..=2).contains(&strip.outputs)
            || !(1..=2).contains(&strip.invert.len())
            || mode.is_some_and(|m| m.inputs() != strip.invert.len() || strip.outputs != 2)
        {
            return Err("Неподдерживаемое число входов или выходов дорожки".into());
        }
        let pan = mode
            .map(|m| Panner::new(m, strip.position, strip.width))
            .transpose()?;
        // A saved static route starts settled. A second pass (normalization)
        // must not introduce a ramp or carry an earlier block's samples.
        Ok(Self {
            trim: Level::new(rate, strip.trim, levels.trim, true, local)?,
            gain: Level::new(rate, strip.gain, levels.gain, false, local)?,
            unit,
            position: automated
                .position
                .map(|p| Plane::new(p, 1., 0.5, local))
                .transpose()?,
            width: automated
                .width
                .map(|w| Plane::new(w, 1., 0., local))
                .transpose()?,
            pan,
            strip,
            inputs: std::array::from_fn(|_| vec![0.; PAGE]),
            outputs: std::array::from_fn(|_| vec![0.; PAGE]),
        })
    }

    pub(super) fn begin_pass(&mut self) -> Result<()> {
        self.trim.fader.reset(self.trim.manual)?;
        self.gain.fader.reset(self.gain.manual)?;
        Ok(())
    }

    pub(super) fn channels(&self) -> usize {
        self.strip.outputs
    }

    pub(super) fn read(&mut self, disk: &mut DiskPlaylist<File>, at: i64, n: usize) -> Result<()> {
        for (c, data) in self
            .inputs
            .iter_mut()
            .take(self.strip.invert.len())
            .enumerate()
        {
            disk.read(c, at, &mut data[..n])
                .map_err(|e| format!("Ошибка чтения на позиции {at} · {e:?}"))?;
        }
        self.process(at, n)
    }

    pub(super) fn input(&mut self, ch: usize, n: usize) -> &mut [f32] {
        &mut self.inputs[ch][..n]
    }

    pub(super) fn output(&self, ch: usize, n: usize) -> &[f32] {
        &self.outputs[ch][..n]
    }

    pub(super) fn interleave(&self, pcm: &mut [f32]) {
        for (i, frame) in pcm.chunks_exact_mut(self.channels()).enumerate() {
            for (to, from) in frame.iter_mut().zip(self.outputs.iter()) {
                *to = from[i];
            }
        }
    }

    #[cfg(test)]
    fn mix(&mut self, at: i64, pcm: &mut [f32]) -> Result<()> {
        self.process(at, pcm.len() / self.channels())?;
        self.interleave(pcm);
        Ok(())
    }

    pub(super) fn process(&mut self, at: i64, n: usize) -> Result<()> {
        let channels = self.strip.invert.len();
        let [l, r] = &mut self.inputs;
        let mut both = [&mut l[..n], &mut r[..n]];
        let dry = &mut both[..channels];
        for ch in dry.iter() {
            finite(ch)?;
        }
        self.trim.run(dry, at, self.unit)?;
        for (ch, invert) in dry.iter_mut().zip(&self.strip.invert) {
            if *invert {
                for sample in ch.iter_mut() {
                    *sample = -*sample;
                }
            }
        }
        self.gain.run(dry, at, self.unit)?;
        if self.strip.mute {
            for channel in self.outputs.iter_mut().take(self.strip.outputs) {
                channel[..n].fill(0.);
            }
            return Ok(());
        }
        let inputs = [&l[..n], &r[..n]];
        let src = &inputs[..channels];
        let [left, right] = &mut self.outputs;
        let mut outputs = [&mut left[..n], &mut right[..n]];
        let dst = &mut outputs[..self.strip.outputs];
        if let Some(pan) = self.pan.as_mut() {
            if let Some(position) = &mut self.position {
                let p = position.block(at, self.unit, n)?;
                let width = match self.width.as_mut() {
                    Some(w) => w.block(at, self.unit, n)?,
                    None => &[][..],
                };
                pan.process_automated(src, dst, p, width)?;
            } else {
                pan.process(src, dst, 1.)?;
            }
        } else {
            copy_to_outputs(src, dst)?;
        }
        for plane in dst {
            finite(plane)?;
        }
        Ok(())
    }
}

fn finite(data: &[f32]) -> Result<()> {
    if data.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err("Недопустимый отсчёт на дорожке".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn direct() -> Strip {
        Strip {
            trim: 1.75,
            gain: 1.125,
            invert: vec![true, false],
            mute: false,
            position: 0.5,
            width: 1.,
            pan: Pan::Bypass,
            outputs: 2,
        }
    }

    #[test]
    fn static_path_keeps_channel_order_unclipped_levels_and_partial_pages() {
        let mut d = Delivery::new(direct(), 48000).unwrap();
        for n in [PAGE, 1, 7, PAGE - 1] {
            d.inputs[0].fill(1.);
            d.inputs[1].fill(0.25);
            let mut out = vec![f32::NAN; n * 2];
            d.mix(0, &mut out).unwrap();
            assert!(
                out.as_chunks::<2>()
                    .0
                    .iter()
                    .all(|&p| p == [-1.96875, 0.4921875])
            );
        }
    }

    #[test]
    fn muted_strip_still_validates_input_and_clears_the_entire_output() {
        let mut strip = direct();
        strip.mute = true;
        let mut d = Delivery::new(strip, 48000).unwrap();
        d.inputs[1][22] = f32::NAN;
        let mut out = [1.; 46];
        assert!(d.mix(0, &mut out).is_err());
        d.inputs[1][22] = 0.5;
        d.mix(0, &mut out).unwrap();
        assert_eq!(out, [0.; 46]);
    }

    #[test]
    fn play_empty_trim_uses_unity_and_a_seek_resets_the_smoother() {
        let levels = Levels {
            trim: Some(Envelope {
                ticks: vec![],
                mode: "linear".into(),
            }),
            gain: Some(Envelope {
                ticks: vec![(0, 0.2), (4096, 1.), (16384, 0.4)],
                mode: "linear".into(),
            }),
        };
        let mut d = Delivery::prepare(direct(), levels, 48000, 1).unwrap();
        let render = |d: &mut Delivery, at, n| {
            d.inputs[0].fill(1.);
            d.inputs[1].fill(1.);
            let mut out = vec![0.; n * 2];
            d.mix(at, &mut out).unwrap();
            out
        };
        let full = render(&mut d, 0, PAGE);
        assert_eq!(full[..2], [-0.2, 0.2]);
        let continued = render(&mut d, PAGE as i64, 47);
        d.begin_pass().unwrap();
        let tail = render(&mut d, 0, 47);
        assert_eq!(tail, full[..tail.len()]);
        let seek = render(&mut d, PAGE as i64, 47);
        assert_eq!(seek[..2], [-1., 1.]);
        assert_ne!(continued, seek);
        assert_eq!(full, render(&mut d, 0, PAGE));
        assert_eq!(continued, render(&mut d, PAGE as i64, 47));
    }

    #[test]
    fn rejects_unstable_absolute_spline_before_applying_the_coefficient() {
        let points = [
            (0, 0.25),
            (961276, 1.25),
            (961278, 0.125),
            (961279, 1.625),
            (961299, 0.5),
            (966278, 0.75),
        ];
        let levels = Levels {
            trim: None,
            gain: Some(Envelope {
                ticks: points.map(|(at, v)| (at * 5880, v)).into(),
                mode: "spline".into(),
            }),
        };
        let mut d = Delivery::prepare(direct(), levels.clone(), 48000, 5880).unwrap();
        let mut pcm = vec![0.125; 2 * PAGE];
        let err = d.mix(960000, &mut pcm).unwrap_err();
        assert!(err.to_string().contains("Уровень автоматизации"), "{err}");
        assert!(pcm.iter().all(|v| *v == 0.125));
        let mut local =
            Delivery::configure(direct(), levels, PanLevels::default(), 48000, 5880, true).unwrap();
        local.inputs[0].fill(0.25);
        local.mix(960000, &mut pcm).unwrap();
        assert!(pcm.iter().all(|v| v.is_finite() && v.abs() <= 0.875));
        assert!(pcm.iter().any(|v| v.abs() > 0.05));
    }

    #[test]
    fn overflow_and_unknown_channel_layout_do_not_reach_the_writer() {
        let mut d = Delivery::new(direct(), 48000).unwrap();
        d.inputs[0][0] = f32::MAX;
        assert!(d.mix(0, &mut [0.; 2]).is_err());
        let mut bad = direct();
        bad.pan = Pan::Mono;
        assert!(Delivery::new(bad, 48000).is_err());
    }
}
