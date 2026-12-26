// SPDX-License-Identifier: GPL-3.0-or-later
/*
 * Copyright (C) 2016 Paul Davis <paul@linuxaudiosystems.com>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */

// MIX-01. Rust port of log_meter for GPUI, returning normalized height.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/ardour/logmeter.h#L47-L77
use super::*;

fn deflection(db: f32) -> f32 {
    let pct = if db < -70. {
        0.
    } else if db < -60. {
        (db + 70.) * 0.25
    } else if db < -50. {
        (db + 60.) * 0.5 + 2.5
    } else if db < -40. {
        (db + 50.) * 0.75 + 7.5
    } else if db < -30. {
        (db + 40.) * 1.5 + 15.
    } else if db < -20. {
        (db + 30.) * 2. + 30.
    } else if db < 6. {
        (db + 20.) * 2.5 + 50.
    } else {
        115.
    };
    pct / 115.
}
// METER-01. Scale laws, labels and default calibration follow Ardour:
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/ardour/logmeter.h#L79-L170
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/meter_patterns.cc#L709-L852
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/level_meter.cc#L96-L177
// Additional copyright (C) 2013-2019 Robin Gareus, 2015 Tim Mayberry,
// 2008-2011 Carl Hetherington, 2008-2014 David Robillard, 2014 Ben Loftis.
pub(super) const NAMES: [(&str, &str); 11] = [
    ("peak", "Пик (+6 dBFS)"),
    ("peak0", "Пик (0 dBFS)"),
    ("rms", "Среднеквадратичное + пик"),
    ("din", "IEC1/DIN"),
    ("nordic", "IEC1/Nordic"),
    ("bbc", "IEC2/BBC"),
    ("ebu", "IEC2/EBU"),
    ("k20", "K20/RMS"),
    ("k14", "K14/RMS"),
    ("k12", "K12/RMS"),
    ("vu", "VU"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scale {
    Peak,
    Zero,
    Rms,
    Din,
    Nordic,
    Bbc,
    Ebu,
    K(i8),
    Vu,
    Midi,
}
impl Scale {
    fn new(tag: &str) -> Self {
        match tag {
            "peak0" => Self::Zero,
            "rms" => Self::Rms,
            "din" => Self::Din,
            "nordic" => Self::Nordic,
            "bbc" => Self::Bbc,
            "ebu" => Self::Ebu,
            "k20" => Self::K(20),
            "k14" => Self::K(14),
            "k12" => Self::K(12),
            "vu" => Self::Vu,
            _ => Self::Peak,
        }
    }
    fn height(self, db: f32) -> f32 {
        self.calibrated(db, meter_options::Settings::default())
    }
    fn calibrated(self, db: f32, opts: meter_options::Settings) -> f32 {
        // Change deflection, not printed ticks or the underlying readings.
        let lineup = -18 - opts.lineup;
        let offset = match self {
            Self::Vu => lineup - 2 - opts.vu,
            Self::Nordic | Self::Bbc | Self::Ebu => lineup,
            Self::Din => -15 - opts.din,
            _ => 0,
        };
        self.tick(db + offset as f32)
    }
    fn tick(self, db: f32) -> f32 {
        let coeff = |x: f32| 10f32.powf(x / 20.);
        match self {
            Self::Peak | Self::Rms => deflection(db),
            Self::Zero => deflection(db) * 1.15,
            Self::Bbc | Self::Ebu if db < -30. => coeff(db) * 2.2587698,
            Self::Bbc | Self::Ebu => (db + 32.) / 28.,
            Self::Din => (2.3676 * coeff(db)).sqrt().sqrt() - 0.1803,
            Self::Nordic => (db + 60.) / 54.,
            Self::Vu => 6.77165 * coeff(db),
            Self::Midi => db / 127.,
            Self::K(k) => {
                let x = db + k as f32;
                (if x < -40. { coeff(x) * 500. } else { x + 45. }) / (45. + k as f32)
            }
        }
        .clamp(0., 1.)
    }
    fn bands(self) -> [f32; 4] {
        let levels = match self {
            Self::K(k) => [-k - 20, -k, 2 - k, 4 - k],
            Self::Vu => [-26, -23, -20, -18],
            Self::Bbc => [0; 4],
            Self::Ebu => [-24, -18, -9, 0],
            Self::Nordic => [-30, -18, -12, -9],
            Self::Din => [-29, -18, -15, -9],
            Self::Midi => [32, 64, 100, 120],
            _ => [-18, -9, -3, 0],
        };
        levels.map(|v| self.tick(v as f32))
    }
    fn legend(self) -> (&'static str, &'static [i8]) {
        match self {
            Self::K(20) => (
                "K20",
                &[-60, -50, -40, -30, -26, -23, -20, -17, -14, -10, -5, 0],
            ),
            Self::K(14) => ("K14", &[-54, -44, -34, -24, -20, -17, -14, -11, -8, -4, 0]),
            Self::K(_) => ("K12", &[-52, -42, -32, -22, -18, -15, -12, -9, -6, -3, 0]),
            Self::Vu => (
                "VU",
                &[-40, -30, -27, -25, -23, -22, -21, -20, -19, -18, -17],
            ),
            Self::Bbc => ("BBC", &[-30, -26, -22, -18, -14, -10, -6]),
            Self::Ebu => ("EBU", &[-30, -26, -22, -18, -14, -10, -6]),
            Self::Nordic => ("NOR", &[-54, -48, -42, -36, -30, -24, -18, -12, -9]),
            Self::Din => ("DIN", &[-59, -39, -29, -19, -14, -9, -4]),
            Self::Zero => ("dBFS", &[-50, -40, -30, -25, -20, -18, -15, -10, -5, -3, 0]),
            Self::Midi => ("MIDI", &[16, 32, 48, 64, 80, 96, 112, 127]),
            _ => (
                if self == Self::Rms { "RMS" } else { "dBFS" },
                &[-50, -40, -30, -25, -20, -18, -15, -10, -5, -3, 0, 3],
            ),
        }
    }
    fn label(self, db: i8) -> String {
        let v = match self {
            Self::K(k) => db + k,
            Self::Vu => db + 20,
            Self::Bbc => return ((db + 34) / 4).to_string(),
            Self::Ebu | Self::Nordic if db == -18 => return "TST".into(),
            Self::Ebu | Self::Nordic => db + 18,
            Self::Din => db + 9,
            Self::Midi => return db.to_string(),
            _ if db == 0 => return "+0".into(),
            _ => db,
        };
        if v > 0 {
            format!("+{v}")
        } else {
            v.to_string()
        }
    }
    // Intermediate marks from meter_patterns.cc, lines 370–550.
    fn minor(self) -> &'static [f32] {
        match self {
            Self::K(14) => &[-10.],
            Self::K(12) => &[-8.],
            Self::K(_) => &[-16.],
            Self::Vu => &[-35., -26., -24., -20.5, -19.5],
            Self::Ebu => &[-28., -24., -20., -16., -12., -9., -8.],
            Self::Nordic => &[-57., -51., -45., -39., -33., -27., -21., -15., -6.],
            Self::Din => &[
                -54., -34., -24., -18., -15., -13., -12., -11., -10., -8., -7., -6., -5., -3.,
            ],
            Self::Bbc | Self::Midi => &[],
            Self::Zero => &[
                -60., -19., -17., -16., -14., -13., -12., -11., -9., -8., -7., -6., -4., -2., -1.,
            ],
            Self::Peak | Self::Rms => &[
                -60., -19., -17., -16., -14., -13., -12., -11., -9., -8., -7., -6., -4., -2., -1.,
                1., 2., 4., 5.,
            ],
        }
    }
    fn ink(self, db: i8) -> u32 {
        match self {
            Self::K(k) if db + k < 0 => 0x51c953,
            Self::K(k) if db + k < 4 => 0xe3ce49,
            Self::K(_) => RED,
            Self::Peak | Self::Zero | Self::Rms if db >= 0 => RED,
            Self::Vu if db > -20 => RED,
            Self::Din if db > -9 => RED,
            _ => MUTED,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Peak {
    level: f32,
    until: Option<Instant>,
}
impl Peak {
    fn observe(&mut self, level: f32, at: Instant, span: Duration) -> bool {
        if level > 0. && level >= self.level {
            self.level = level;
            self.until = Some(at + span);
            false
        } else if self.until.is_some_and(|end| at >= end) {
            self.level = 0.;
            self.until = None;
            true
        } else {
            false
        }
    }
    fn mark(self) -> f32 {
        if self.until.is_some() { self.level } else { 0. }
    }
}
struct History {
    scale: Scale,
    point: String,
    peaks: Vec<Peak>,
}
#[derive(Default)]
pub(super) struct Holds {
    options: meter_options::Settings,
    strips: HashMap<String, History>,
}
impl Holds {
    pub fn update(
        &mut self,
        options: meter_options::Settings,
        s: &State,
        t: &daw_control::engine::Transport,
        at: Instant,
    ) -> bool {
        let mut changed = false;
        if self.options != options {
            self.strips.clear();
            self.options = options;
            changed = true;
        }
        let Some(a) = t.analysis.as_ref().filter(|_| options.hold_ms > 0) else {
            return changed;
        };
        let span = Duration::from_millis(options.hold_ms.into());
        self.strips.retain(|id, _| a.channels.contains_key(id));
        for r in &s.music.console {
            let scale = Scale::new(&r.meter_type);
            // RMS and K have the independent sample-peak trace instead.
            if matches!(scale, Scale::K(_) | Scale::Rms)
                || a.maxima.get(&r.id).is_none_or(Option::is_none)
            {
                self.strips.remove(&r.id);
                continue;
            }
            let source = if matches!(scale, Scale::Peak | Scale::Zero) {
                &a.channels
            } else {
                &a.indicators
            };
            let Some(row) = source.get(&r.id) else {
                continue;
            };
            if !self.strips.contains_key(&r.id) {
                self.strips.insert(
                    r.id.clone(),
                    History {
                        scale,
                        point: r.meter_point.clone(),
                        peaks: Vec::new(),
                    },
                );
            }
            let h = self.strips.get_mut(&r.id).unwrap();
            if h.scale != scale || h.point != r.meter_point || h.peaks.len() != row.len() {
                h.scale = scale;
                h.point.clone_from(&r.meter_point);
                h.peaks = vec![Peak::default(); row.len()];
            }
            for (p, v) in h.peaks.iter_mut().zip(row) {
                changed |= p.observe(v.map_or(0., |db| scale.calibrated(db, options)), at, span);
            }
        }
        changed
    }
}

impl Live {
    pub(super) fn meter(
        &self,
        cx: &Context<Live>,
        s: &State,
        r: &Strip,
        legend_height: f32,
    ) -> Div {
        let id = r.id.clone();
        self.meter_display(s, r, legend_height).on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.pick(
                    patchbay::Picker::Meter(
                        id.clone(),
                        e.modifiers.control && e.modifiers.shift,
                        true,
                    ),
                    e.position,
                );
                cx.notify()
            }),
        )
    }

    pub(super) fn meter_display(&self, s: &State, r: &Strip, legend_height: f32) -> Div {
        let full = legend_height > 0.;
        let options = self.views.current.metering;
        let transport = &s.snap.session.transport;
        let analysis = transport.analysis.as_ref();
        let audio = r.meter_channels.min(32);
        let midi = r.meter_midi.min(32);
        let n = (audio + midi).max(1);
        let scale = if audio == 0 && midi > 0 {
            Scale::Midi
        } else {
            Scale::new(&r.meter_type)
        };
        let mut levels = [0.; 64];
        let mut peaks = [0.; 64];
        if let Some(v) = analysis.and_then(|a| a.midi_activity.get(&r.id)) {
            for (p, value) in levels[..midi].iter_mut().zip(v) {
                *p = value.clamp(0., 1.);
            }
        }
        let raw = analysis.and_then(|a| a.channels.get(&r.id));
        let body = if matches!(scale, Scale::Peak | Scale::Zero) {
            raw
        } else {
            analysis.and_then(|a| a.indicators.get(&r.id))
        };
        let held = self.meter_history.strips.get(&r.id).filter(|h| {
            h.scale == scale && h.point == r.meter_point && self.meter_history.options == options
        });
        for i in 0..audio {
            let peak = raw.and_then(|a| a.get(i).copied().flatten()).or_else(|| {
                if raw.is_none() && r.master && i == 0 {
                    transport.master_peak_db
                } else {
                    None
                }
            });
            if matches!(scale, Scale::Rms | Scale::K(_)) {
                peaks[midi + i] = peak.map_or(0., |v| scale.height(v));
            } else if let Some(p) = held.and_then(|h| h.peaks.get(i)) {
                peaks[midi + i] = p.mark();
            }
            levels[midi + i] = body
                .and_then(|v| v.get(i).copied().flatten())
                .or_else(|| if body.is_none() { peak } else { None })
                .map_or(0., |v| scale.calibrated(v, options));
        }
        let (unit, tick_list) = scale.legend();
        let mut bands = scale.bands();
        if matches!(scale, Scale::Peak | Scale::Zero | Scale::Rms) {
            bands[0] = scale.tick(options.lineup as f32);
        }
        let mut col =
            div()
                .flex()
                .flex_none()
                .h_full()
                .gap(px(5.))
                .w(px(if full { 48. } else { 7. }));
        let light = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let h = f32::from(b.size.height);
                let wide = f32::from(b.size.width);
                if h < 1. || wide < 1. {
                    return;
                }
                let dpi = win.scale_factor();
                let pixel = 1. / dpi;
                let bars = n.min((wide * dpi * 0.5).max(1.) as usize);
                let stride = wide / bars as f32;
                let mut draw = |x, y, l, v, color| {
                    if l > 0. && v > 0. {
                        win.paint_quad(fill(
                            Bounds::new(b.origin + point(px(x), px(y)), size(px(l), px(v))),
                            rgb(color),
                        ))
                    }
                };
                draw(0., 0., wide, h, 0x141414);
                for i in 0..bars {
                    let x = stride * i as f32;
                    let width = (stride - pixel).max(pixel);
                    let range = i * n / bars..(i + 1) * n / bars;
                    let level = levels[range.clone()].iter().copied().fold(0., f32::max);
                    let peak = peaks[range.clone()].iter().copied().fold(0., f32::max);
                    draw(x, 0., width, h, 0x303030);
                    if range.end <= midi {
                        draw(x, h * (1. - level), width, h * level, 0x63b5ec);
                    } else {
                        let mut lo = 0.;
                        let colors = if scale == Scale::Bbc {
                            [0xe9ecea; 5]
                        } else {
                            [0x379243, 0x53c65a, 0xb1cf47, 0xf2bc33, 0xef4537]
                        };
                        for (hi, c) in bands.into_iter().chain([1.]).zip(colors) {
                            let top = hi.min(level);
                            if top > lo {
                                draw(x, h * (1. - top), width, h * (top - lo), c);
                            }
                            if level <= hi {
                                break;
                            }
                            lo = hi;
                        }
                        if peak > 0. {
                            let y = (h * (1. - peak)).min((h - 2. * pixel).max(0.));
                            draw(
                                x,
                                y,
                                width,
                                2. * pixel,
                                if peak >= bands[3] { 0xff9a70 } else { 0xb3f3af },
                            );
                        }
                    }
                }
                if full {
                    for &db in scale.minor() {
                        let y = (h - pixel) * (1. - scale.tick(db));
                        let color = scale.ink(db.floor() as i8);
                        draw(-1., y, 1., pixel, color);
                        draw(wide, y, 1., pixel, color);
                    }
                    for &db in tick_list {
                        let y = (h - pixel) * (1. - scale.tick(db as f32));
                        draw(-2., y, 2., pixel, scale.ink(db));
                        draw(wide, y, 2., pixel, scale.ink(db));
                    }
                }
            },
        )
        .size_full();
        let meter_width = if !full {
            6.
        } else if n > 2 {
            24.
        } else {
            13.
        };
        col = col.child(
            div()
                .w(px(meter_width))
                .h_full()
                .border_1()
                .border_color(rgb(BLACK))
                .child(light),
        );
        if full {
            let mut ticks = stack().h_full().relative().flex_1();
            let mut last = -10.;
            for &db in tick_list.iter().rev() {
                let y = 1. - scale.tick(db as f32);
                // Keep printed labels clear of one another and of the scale
                // legend in the short mixer, while retaining every tick.
                if y * legend_height - last < 9. || (1. - y) * legend_height < 12. {
                    continue;
                }
                last = y * legend_height;
                ticks = ticks.child(
                    label(scale.label(db), scale.ink(db))
                        .absolute()
                        .top(relative(y))
                        .mt(px(-4.))
                        .text_size(px(8.5))
                        .line_height(px(8.5)),
                );
            }
            col = col.child(
                ticks.child(
                    label(unit, MUTED)
                        .bottom_0()
                        .absolute()
                        .text_size(px(7.))
                        .line_height(px(8.)),
                ),
            );
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::meter_options::{LINE, Settings, VU};
    use super::{NAMES, Peak, Scale, deflection};

    #[test]
    fn native_lineup_and_independent_din_reference() {
        let mut p = Settings::default();
        for level in LINE {
            p.lineup = level;
            for scale in [Scale::Bbc, Scale::Ebu, Scale::Nordic] {
                assert_eq!(scale.calibrated(level as f32, p), scale.tick(-18.));
            }
            assert_eq!(Scale::Din.calibrated(-15., p), Scale::Din.tick(-15.));
            for vu in VU {
                p.vu = vu;
                assert_eq!(
                    Scale::Vu.calibrated((level + vu) as f32, p),
                    Scale::Vu.tick(-20.)
                );
            }
            assert_eq!(Scale::Peak.calibrated(-15., p), Scale::Peak.tick(-15.));
        }
        p.din = -24;
        assert_eq!(Scale::Din.calibrated(-24., p), Scale::Din.tick(-15.));
        p.threshold_tenths = -11;
        assert!(!p.alarm(Some(-1.11)));
        assert!(p.alarm(Some(-1.1)));
        assert!(!p.alarm(None));
    }
    #[test]
    fn hold_is_based_on_time_not_redraw_count() {
        let mut mark = Peak::default();
        let now = std::time::Instant::now();
        let span = std::time::Duration::from_secs(4);
        mark.observe(0.7, now, span);
        for i in 1..3999 {
            mark.observe(0.1, now + std::time::Duration::from_millis(i), span);
        }
        assert_eq!(mark.mark(), 0.7);
        assert!(mark.observe(0., now + span, span));
        assert_eq!(mark.mark(), 0.);
        mark.observe(0.2, now + span, span);
        assert_eq!(mark.mark(), 0.2);
    }

    #[test]
    fn native_tick_calibration() {
        for (key, _) in NAMES {
            let s = Scale::new(key);
            let (_, ticks) = s.legend();
            assert!(
                ticks
                    .windows(2)
                    .all(|p| s.tick(p[0] as f32) < s.tick(p[1] as f32)),
                "{key}"
            );
            assert!(s.bands().windows(2).all(|p| p[0] <= p[1]));
            assert_eq!(s.height(f32::NEG_INFINITY), 0.);
            assert_eq!(s.height(20.), 1.);
        }
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.00001);
        near(Scale::K(14).height(-14.), 45. / 59.);
        near(Scale::K(14).height(-54.), 5. / 59.);
        near(Scale::Bbc.height(-18.), 0.5);
        near(Scale::Vu.height(-14.), Scale::Vu.tick(-20.));
        near(Scale::Zero.height(-20.), 0.5);
        assert_eq!(Scale::K(14).label(0), "+14");
        assert_eq!(Scale::K(14).label(-14), "0");
        assert_eq!(Scale::Ebu.label(-18), "TST");
    }
    #[test]
    fn matches_ardour_peak_scale() {
        for (db, expected) in [
            (-90., 0.),
            (-70., 0.),
            (-60., 2.5),
            (-50., 7.5),
            (-40., 15.),
            (-30., 30.),
            (-20., 50.),
            (0., 100.),
            (6., 115.),
            (12., 115.),
        ] {
            assert!((deflection(db) * 115. - expected).abs() < 0.00001);
        }
    }
}
