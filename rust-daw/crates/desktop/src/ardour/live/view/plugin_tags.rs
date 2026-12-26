// SPDX-License-Identifier: GPL-3.0-or-later
//! HOST-02. Normalize LV2 class labels, VST categories and common vendor names.
use super::*;
use daw_control::engine::Effect;

pub(super) fn maker(e: &Effect) -> &str {
    let name = e.maker.trim();
    if e.uri.contains("lsp-plug.in/") || name.starts_with("LSP VST") {
        return "LSP";
    }
    if e.uri.contains("calf.sourceforge") {
        return "Calf";
    }
    if e.uri.contains("eq10q.sourceforge") {
        return "EQ10Q";
    }
    if name.is_empty() {
        "Без автора"
    } else {
        name
    }
}
pub(super) fn kind(e: &Effect) -> &'static str {
    let c = e.category.to_lowercase();
    let n = e.name.to_lowercase();
    let s = format!(" {c} {n} ");
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if has(&[
        "instrument",
        "synth",
        "sampler",
        "piano",
        "генератор",
        "инструмент",
    ]) {
        "Инструмент"
    } else if has(&["de-ess", "deess", "de ess", "де-эсс"]) {
        "Деэссер"
    } else if has(&[
        "noise",
        "de-click",
        "de-clip",
        "de-hum",
        "de-reverb",
        "de-plosive",
        "repair",
        "de-crackle",
        "de-rustle",
        "de-wind",
        "isolate",
        "deconstruct",
        "mouth de",
        "breath control",
        "restoration",
    ]) {
        "Реставрация"
    } else if has(&["compres", "compress", "компресс", " comp "]) {
        "Компрессор"
    } else if has(&[
        "equaliz",
        "equalis",
        " eq",
        "graphiceq",
        "parametriceq",
        "эквалай",
        "pro-q",
    ]) {
        "Эквалайзер"
    } else if has(&["limit", "maximiz", "лимитер"]) {
        "Лимитер"
    } else if has(&["gate", "expand", "экспанд"]) {
        "Гейт / экспандер"
    } else if has(&[
        "clipper",
        "saturat",
        "distort",
        "overdrive",
        "exciter",
        "tube",
        "waveshap",
        "harmonic",
    ]) {
        "Насыщение"
    } else if has(&["reverb", "reverber", "реверб", "convolution"]) {
        "Ревербератор"
    } else if has(&["delay", "echo", "задерж"]) {
        "Дилей"
    } else if has(&["meter", "analy", "spectrum", "loudness", "visual", "анализ"]) {
        "Анализатор"
    } else if has(&["filter", "фильтр", " lowpass", " highpass"]) {
        "Фильтр"
    } else if has(&["pitch", "tune", "vocal", "vocoder"]) {
        "Высота тона"
    } else if has(&["chorus", "flanger", "phas", "modulat", "tremolo"]) {
        "Модуляция"
    } else if has(&["dynamics", "transient", "динамик"]) {
        "Динамика"
    } else if has(&["gain", "amplifier", "utility", "pan ", "width", "tools"]) {
        "Утилита"
    } else {
        "Прочее"
    }
}
pub(super) struct Tags {
    pub facets: [String; 3],
    pub search: String,
}
impl Tags {
    pub fn from(e: &Effect) -> Self {
        let facets = [kind(e).into(), maker(e).into(), e.format.clone()];
        let search = format!(
            "{} {} {} {} {} {} {} {}×{} {} {} {}",
            e.name,
            e.maker,
            e.category,
            e.uri,
            facets[0],
            facets[1],
            e.format,
            e.inputs,
            e.outputs,
            match e.outputs {
                1 => "моно mono",
                2 => "стерео stereo",
                _ => "",
            },
            if patchbay::sidechain(e) {
                "sc sidechain сайдчейн боковая цепь дакинг ducking"
            } else {
                ""
            },
            if native_ui::available()
                && (e.format.starts_with("Windows ") || native_ui::has_module(&e.uri))
            {
                "окно native gui"
            } else {
                "регуляторы generic"
            }
        )
        .to_lowercase();
        Self { facets, search }
    }
}
#[cfg(test)]
mod tests {
    use super::{Effect, kind};
    #[test]
    fn classes_do_not_conflate_restoration_with_reverb() {
        for (name, category, want) in [
            ("RX 11 De-reverb", "Fx|Reverb", "Реставрация"),
            ("ACE EQ", "Filter Plugin", "Эквалайзер"),
            ("SC Compressor", "Dynamics", "Компрессор"),
            ("Poly", "Instrument|Synth", "Инструмент"),
            ("RX 11 De-ess", "Dynamics", "Деэссер"),
        ] {
            let e = Effect {
                key: 0,
                format: "LV2".into(),
                name: name.into(),
                uri: String::new(),
                maker: String::new(),
                category: category.into(),
                inputs: 2,
                outputs: 2,
            };
            assert_eq!(kind(&e), want);
        }
    }
}
