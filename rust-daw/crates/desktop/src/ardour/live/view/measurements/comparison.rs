// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only comparison of exactly two native clip.loudness measurements.
//! Tab order is stable across navigation. There is no audition or edit here.
use super::*;
use daw_lab_audio::loudness::compare::{LevelMatch, LevelTrim, MeasuredLevel, match_levels};

/// Use the edit sequence's exact clock, never display refresh rate, session
/// timecode, individual media FPS or a rounded floating-point approximation.
pub(super) fn film_rate(film: &Value, rate: u32) -> Option<[u32; 2]> {
    if film["rate"].as_u64()? != u64::from(rate) {
        return None;
    }
    let num = film["ticks_per_second"].as_u64().filter(|v| *v > 0)?;
    let den = film["frame_ticks"].as_u64().filter(|v| *v > 0)?;
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some([(num / a).try_into().ok()?, (den / a).try_into().ok()?])
}

pub(super) enum Pair {
    Ready(LevelMatch, usize),
    Unavailable(&'static str),
}

impl Measurements {
    pub(super) fn comparison(&self, revision: u64) -> Option<Pair> {
        if !self.panel.visible || self.busy() || self.error.is_some() {
            return None;
        }
        let report = self.report.as_ref()?;
        let [a, b] = report.rows.as_slice() else {
            return None;
        };
        if report.revision != revision {
            return Some(Pair::Unavailable(crate::tr(
                "Измерения устарели. Для сравнения нажмите F5",
            )));
        }
        if a.peaks.len() != b.peaks.len() {
            return Some(Pair::Unavailable(crate::tr(
                "Для сравнения нужно одинаковое число каналов",
            )));
        }
        if a.region.is_empty() != b.region.is_empty() {
            return Some(Pair::Unavailable(crate::tr(
                "Выберите две области или два диапазона",
            )));
        }
        let measured = |source: &Source| {
            source.levels.integrated_lufs.map(|v| MeasuredLevel {
                frames: source.analyzed,
                integrated_lufs: f64::from(v),
            })
        };
        let (Some(first), Some(second)) = (measured(a), measured(b)) else {
            return Some(Pair::Unavailable(crate::tr(
                "Для сравнения нужны два измерения LUFS-I",
            )));
        };
        Some(match match_levels(report.rate, first, second, self.fps) {
            Ok(levels) => Pair::Ready(levels, a.peaks.len()),
            Err(_) => Pair::Unavailable(crate::tr("Недостаточно данных для сравнения LUFS-I")),
        })
    }
}

impl Pair {
    pub(super) fn status(&self) -> Value {
        let Self::Ready(levels, channels) = self else {
            return Value::Null;
        };
        let mut data = json!(levels);
        data["channels"] = json!(channels);
        data["a"]["tab"] = json!(0);
        data["b"]["tab"] = json!(1);
        data
    }

    pub(super) fn view(&self, ui: Chrome, tab: usize) -> Div {
        let bar = stack()
            .w_full()
            .h(px(48.))
            .flex_none()
            .justify_center()
            .bg(rgb(ui.raised))
            .border_b_1()
            .border_color(rgb(ui.edge));
        let levels = match self {
            Self::Ready(levels, _) => levels,
            Self::Unavailable(reason) => {
                return bar.items_center().child(
                    pack()
                        .child(label("A/B", ui.accent).mr_1())
                        .child(label(*reason, ui.text)),
                );
            }
        };
        bar.child(
            pack()
                .w_full()
                .px_1()
                .child(side(ui, "A", levels.a, tab == 0))
                .child(side(ui, "B", levels.b, tab == 1)),
        )
        .child(
            label(difference(levels), ui.sub)
                .w_full()
                .text_center()
                .line_height(px(19.))
                .truncate(),
        )
    }
}

fn side(ui: Chrome, name: &'static str, level: LevelTrim, selected: bool) -> Div {
    let advice = if level.gain_db == 0.0 {
        crate::tr("не менять").to_owned()
    } else if level.gain_db > -0.01 {
        crate::tr("ослабить < 0,01 дБ").to_owned()
    } else {
        crate::i18n::message(
            "ослабить на {:.2} дБ",
            &[format_args!("{:.2}", -level.gain_db)],
        )
        .replace('.', ",")
    };
    pack()
        .flex_1()
        .min_w_0()
        .h(px(22.))
        .gap(px(6.))
        .justify_center()
        .child(label(name, if selected { ui.accent } else { ui.sub }).font_weight(FontWeight::BOLD))
        .child(
            label(
                format!("{:.2} LUFS-I", level.integrated_lufs).replace('.', ","),
                ui.text,
            )
            .font_weight(FontWeight::MEDIUM),
        )
        .child(label("·", ui.sub))
        .child(
            label(
                advice,
                if level.gain_db < 0.0 {
                    ui.mint()
                } else {
                    ui.sub
                },
            )
            .truncate(),
        )
}

fn difference(levels: &LevelMatch) -> String {
    let integer = |v: i64| {
        if v == 0 {
            "0".to_owned()
        } else {
            format!("{v:+}")
        }
    };
    let signed = |value: f64, precision| {
        if value == 0.0 {
            "0".to_owned()
        } else if precision == 2 && value.abs() < 0.005 {
            "≈0".to_owned()
        } else {
            format!("{value:+.precision$}").replace('.', ",")
        }
    };
    let mut line = crate::i18n::message(
        "B − A     {} LU    ·    {} отсч.    ·    {} мс",
        &[
            format_args!("{}", signed(levels.delta_lu, 2)),
            format_args!("{}", integer(levels.delta_samples)),
            format_args!("{}", signed(levels.delta_ms, 3)),
        ],
    );
    if let (Some(frames), Some([num, den])) = (levels.delta_video_frames, levels.fps) {
        let fps = if den == 1 {
            num.to_string()
        } else {
            format!("{num}/{den}")
        };
        line.push_str(&crate::i18n::message(
            "    ·    {} кадр. при {fps} к/с",
            &[format_args!("{}", integer(frames)), format_args!("{fps}")],
        ));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::{HEIGHT, Measurements, Pair, Report, Value, WIDTH, difference, film_rate, json};
    use std::sync::mpsc;

    fn row(id: &str, frames: u64, integrated: f32) -> Value {
        json!({
            "name": "Same name", "track": "track", "region": id,
            "start": 2000, "end": 2000 + frames, "analyzed": frames,
            "peaks": [vec![[0.0, 0.0]; WIDTH]], "overs": [[]],
            "freq_y": vec![0; 6], "histogram": [], "spectrum_hex": "00".repeat(WIDTH * HEIGHT),
            "integrated_lufs": integrated, "sample_dbfs": -2., "true_dbtp": -1.,
            "short_lufs": -14., "momentary_lufs": -12., "range_lu": 3.25
        })
    }

    fn pair() -> Measurements {
        let rows = [row("aa", 480000, -21.25), row("bb", 513600, -17.5)];
        let report = Report::decode(json!({"rate":48000,"revision":7,"rows":rows})).unwrap();
        let mut m = Measurements {
            report: Some(report),
            ..Measurements::default()
        };
        m.panel.visible = true;
        m
    }

    #[test]
    fn two_native_regions_have_stable_tab_order_and_no_invented_movie_clock() {
        let mut m = pair();
        let data = m.status(7);
        assert_eq!(data["rows"][0]["region"], "aa");
        assert_eq!(data["rows"][1]["region"], "bb");
        let comparison = &data["comparison"];
        assert_eq!(
            comparison,
            &json!({
                "a": {"tab":0, "frames":480000, "integrated_lufs":-21.25, "gain_db":0.0},
                "b": {"tab":1, "frames":513600, "integrated_lufs":-17.5, "gain_db":-3.75},
                "channels":1, "rate":48000, "fps":null, "delta_video_frames":null,
                "target_lufs":-21.25, "delta_lu":3.75, "change":"longer",
                "delta_samples":33600, "delta_ms":700.0
            })
        );
        m.cycle(false);
        m.log = true;
        m.rect = true;
        let changed = m.status(7);
        assert_eq!(changed["tab"], 1);
        assert_eq!(comparison, &changed["comparison"]);
        let Some(Pair::Ready(levels, _)) = m.comparison(7) else {
            panic!()
        };
        assert!(!difference(&levels).contains("кадр"));
    }

    #[test]
    fn edit_clock_is_exact_and_optional() {
        let mut film = json!({"rate":48000, "ticks_per_second":254016000000_u64,
            "frame_ticks":8475667200_u64, "fps":29.97});
        assert_eq!(film_rate(&film, 48000), Some([30000, 1001]));
        assert_eq!(film_rate(&film, 44100), None);
        film["frame_ticks"] = json!(0);
        assert_eq!(film_rate(&film, 48000), None);
        assert_eq!(film_rate(&json!({"rate":48000,"fps":60}), 48000), None);
        film["frame_ticks"] = json!(4233600000_u64);
        let mut m = pair();
        m.fps = film_rate(&film, 48000);
        let rows = &mut m.report.as_mut().unwrap().rows;
        rows.swap(0, 1);
        for r in rows {
            r.region.clear();
        }
        m.report.as_mut().unwrap().rows[1].track = "other".into();
        let data = m.status(7);
        let result = &data["comparison"];
        assert_eq!(result["fps"], json!([60, 1]));
        assert_eq!(result["delta_video_frames"], -42);
        assert_eq!(result["delta_samples"], -33600);
        assert_eq!(result["delta_ms"], -700.0);
        assert_eq!(result["change"], "shorter");
        assert_eq!(result["a"]["gain_db"], -3.75);
        let Some(Pair::Ready(levels, _)) = m.comparison(7) else {
            panic!()
        };
        let line = difference(&levels);
        assert!(line.contains("-42 кадр.") && line.contains("-700,000 мс"));
    }

    #[test]
    fn stale_busy_closed_or_invalid_measurements_never_offer_gain() {
        let mut m = pair();
        assert!(matches!(m.comparison(8), Some(Pair::Unavailable(_))));
        assert_eq!(m.status(8)["stale"], true);
        assert!(m.status(8)["comparison"].is_null());
        m.request = Some(mpsc::channel().1);
        assert!(m.status(7)["comparison"].is_null());
        m.request = None;
        m.panel.visible = false;
        assert!(m.status(7)["comparison"].is_null());
        m.panel.visible = true;
        m.report.as_mut().unwrap().rows[0].region.clear();
        assert!(m.status(7)["comparison"].is_null());
        m.report.as_mut().unwrap().rows[1].region.clear();
        m.report.as_mut().unwrap().rows[1].peaks.push(vec![]);
        assert!(m.status(7)["comparison"].is_null());
        m.report.as_mut().unwrap().rows[1].peaks.pop();
        // The native maxima and peaks must never substitute for missing I.
        m.report.as_mut().unwrap().rows[0].levels.integrated_lufs = None;
        assert!(m.status(7)["comparison"].is_null());
        m.report.as_mut().unwrap().rows.remove(0);
        assert!(m.comparison(7).is_none());
    }

    #[test]
    fn a_fresh_measurement_can_change_the_recommended_side() {
        let mut m = pair();
        let old = m.status(7);
        assert_eq!(old["comparison"]["a"]["gain_db"], 0.0);
        assert_eq!(old["comparison"]["b"]["gain_db"], -3.75);
        assert!(m.status(8)["comparison"].is_null());
        let report = m.report.as_mut().unwrap();
        report.revision = 8;
        report.rows[1].levels.integrated_lufs = Some(-23.5);
        let new = m.status(8);
        assert_eq!(new["comparison"]["a"]["gain_db"], -2.25);
        assert_eq!(new["comparison"]["b"]["gain_db"], 0.0);
        assert_eq!(new["comparison"]["target_lufs"], -23.5);
        assert_eq!(old["rows"][0], new["rows"][0]);
    }
}
