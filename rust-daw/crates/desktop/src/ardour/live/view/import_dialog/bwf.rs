// SPDX-License-Identifier: GPL-3.0-or-later
//! Surface only a complete BWF batch, in the same source order used at
//! confirmation. Range endpoints are chronological, irrespective of order.
use super::{Dialog, Value, Width, json, supported};

pub(super) enum Placement<'a> {
    Off,
    Loading,
    Error(String),
    Ready {
        positions: &'a [i64],
        first: i64,
        last: i64,
    },
}

impl Placement<'_> {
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
            } => json!({
                "state":"ready","count":positions.len(),"positions":positions,
                "first":first,"last":last,"error":null,
            }),
        }
    }
    pub(super) fn hint(&self, note: &str) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Loading => Some("Проверяю метки BWF…".into()),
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
            } => {
                let range = if first == last {
                    first.to_string()
                } else {
                    format!("{first} … {last}")
                };
                let action = match note {
                    super::channels::RESET => "Каналы снова как в файле",
                    "" => "B отключает метки",
                    message => return Some(message.to_owned()),
                };
                Some(format!(
                    "Метки BWF · {}   Начало в сэмплах · {range}   {action}",
                    positions.len()
                ))
            }
        }
    }
}

impl Dialog {
    pub(super) fn placement(&self) -> Placement<'_> {
        if !self.stamped() {
            return Placement::Off;
        }
        match &self.width {
            Width::Loading(_) => Placement::Loading,
            Width::Error(e) => Placement::Error(e.clone()),
            Width::Ready(p) => match &p.origins {
                Ok(positions) => match positions.iter().min().zip(positions.iter().max()) {
                    Some((&first, &last)) => Placement::Ready {
                        positions,
                        first,
                        last,
                    },
                    None => Placement::Error("Отметьте файл с меткой BWF".into()),
                },
                Err(message) => Placement::Error(message.clone()),
            },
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
                    Placement::Error(format!("{name} · нужен WAV или RF64 с меткой BWF"))
                } else {
                    Placement::Error("Отметьте файл с меткой BWF".into())
                }
            }
        }
    }
}
