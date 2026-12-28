// SPDX-License-Identifier: GPL-3.0-or-later
//! Surface only a complete BWF batch, in the same source order used at
//! confirmation. Range endpoints are chronological, irrespective of order.
use super::{Dialog, Value, Width, json, supported};

pub(super) enum Placement {
    Off,
    Loading,
    Error(String),
    Ready {
        positions: Vec<i64>,
        relative: bool,
        first: i64,
        last: i64,
    },
}

impl Placement {
    pub(super) fn can_submit(&self) -> bool {
        matches!(self, Self::Off | Self::Ready { .. })
    }
    pub(super) fn status(&self) -> Value {
        match self {
            Self::Off => Value::Null,
            Self::Loading => json!({"state":"loading","error":null}),
            Self::Error(error) => json!({"state":"error","error":error}),
            Self::Ready {
                positions,
                first,
                last,
                ..
            } => json!({
                "state":"ready","count":positions.len(),"positions":positions,
                "first":first,"last":last,"error":null,
            }),
        }
    }
    pub(super) fn hint(&self, note: &str) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Loading => Some(crate::tr("Проверяю метки BWF…").into()),
            Self::Error(error) => {
                // Leave room for the reason even with a long recording name.
                // Keep the full diagnostic available through status().
                if let Some((name, reason)) = error.rsplit_once(" · ")
                    && name.chars().count() > 32
                {
                    let head: String = name.chars().take(16).collect();
                    let tail: String = name.chars().skip(name.chars().count() - 12).collect();
                    return Some(format!("{head}…{tail} · {reason}"));
                }
                Some(error.clone())
            }
            Self::Ready {
                positions,
                first,
                last,
                relative,
            } => {
                let range = if first == last {
                    first.to_string()
                } else {
                    format!("{first} … {last}")
                };
                let action = match note {
                    super::channels::RESET => crate::tr("Каналы снова как в файле"),
                    "" if *relative => crate::tr("Shift+B отключает сдвиг"),
                    "" => crate::tr("B отключает метки"),
                    message => return Some(message.to_owned()),
                };
                let mode = if *relative {
                    crate::tr("BWF от точки")
                } else {
                    crate::tr("Метки BWF")
                };
                Some(crate::i18n::message(
                    "{mode} · {}   Начало в сэмплах · {range}   {action}",
                    &[
                        format_args!("{mode}"),
                        format_args!("{}", positions.len()),
                        format_args!("{range}"),
                        format_args!("{action}"),
                    ],
                ))
            }
        }
    }
}

impl Dialog {
    pub(super) fn anchor(&self) -> Option<i64> {
        (self.stamped() && self.relative).then(|| self.at())
    }
    pub(super) fn audio_key(&mut self, key: &str, shift: bool) {
        if matches!(key, "b" | "и" | "B" | "И") && self.pcm() && self.target != 2 {
            self.toggle_bwf(shift);
        } else {
            self.channel_key(key);
        }
    }
    pub(super) fn toggle_bwf(&mut self, relative: bool) {
        self.stamped = !self.stamped || self.relative != relative;
        self.relative = self.stamped && relative;
    }
    pub(super) fn set_point(&mut self, origin: bool) {
        self.stamped = self.anchor().is_some();
        self.relative = self.stamped;
        self.origin = origin;
    }
    pub(super) fn placement(&self) -> Placement {
        if !self.stamped() {
            return Placement::Off;
        }
        match &self.width {
            Width::Loading(_) => Placement::Loading,
            Width::Error(e) => Placement::Error(e.clone()),
            Width::Ready(p) => {
                match p.preview_origins(self.channels, self.anchor(), self.quality) {
                    Ok(positions) => match positions.iter().min().zip(positions.iter().max()) {
                        Some((&first, &last)) => Placement::Ready {
                            positions,
                            relative: self.relative,
                            first,
                            last,
                        },
                        None => Placement::Error(crate::tr("Отметьте файл с меткой BWF").into()),
                    },
                    Err(message) => Placement::Error(message),
                }
            }
            Width::None => {
                if let Some(path) = self
                    .checked
                    .iter()
                    .copied()
                    .filter(|&i| !supported(&self.choices[i]))
                    .min()
                    .map(|i| &self.choices[i])
                {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    Placement::Error(crate::i18n::message(
                        "{name} · нужен WAV или RF64 с меткой BWF",
                        &[format_args!("{name}")],
                    ))
                } else {
                    Placement::Error(crate::tr("Отметьте файл с меткой BWF").into())
                }
            }
        }
    }
}
