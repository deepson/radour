// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline source-frame review. A source may be cut into multiple sequences
//! or repeated several times within a sequence. Never guess a missing time map.
//! Frame numbers start at zero. All returned frame and sample ranges exclude
//! the right endpoint. No media or project files are accessed here.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub mod notes;
pub mod picture;
pub mod transfer;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub sample_rate: u32,
    pub cuts: Vec<Cut>,
    pub anchor: Anchor,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cut {
    pub id: String,
    /// Output rate [numerator, denominator]. Source PTS can differ.
    pub fps: [u32; 2],
    pub inserts: Vec<Insert>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Insert {
    pub id: String,
    pub shot: String,
    pub version: String,
    pub start: u64,
    pub length: u64,
    pub map: FrameMap,
    /// Visible source rectangle after a static crop. Omit only for full frame.
    #[serde(default)]
    pub crop: Option<Rect>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum FrameMap {
    /// Source and output indices advance together, one frame per frame.
    OneToOne {
        first: u64,
    },
    /// Source index for each output frame, including freezes, VFR and reverse.
    Table(Vec<u64>),
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub shot: String,
    pub version: String,
    pub frame: u64,
    /// None means every use of this exact source version.
    #[serde(default)]
    pub only: Option<Placement>,
    #[serde(default)]
    pub area: Option<Rect>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub cut: String,
    pub insert: String,
}

/// Normalised [left, top, right, bottom] coordinates in the source image.
pub type Rect = [f64; 4];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Resolution {
    pub hits: Vec<Hit>,
    pub unresolved: Vec<Unresolved>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Hit {
    pub target: Placement,
    pub frames: [u64; 2],
    pub samples: [u64; 2],
    /// In output coordinates. A hidden area must not be drawn at the edge.
    pub area: Option<Rect>,
    pub visibility: Visibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Full,
    Partial,
    Hidden,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unresolved {
    pub target: Option<Placement>,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Missing,
    SourceChanged,
    MapRequired,
    Trimmed,
}

fn identifier(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}
fn valid([l, t, r, b]: Rect) -> bool {
    l >= 0. && t >= 0. && r <= 1. && b <= 1. && l < r && t < b
}

fn transform(area: Option<Rect>, crop: Option<Rect>) -> (Option<Rect>, Visibility) {
    let (Some([l, t, r, b]), Some([x, y, u, v])) = (area, crop) else {
        return (area, Visibility::Full);
    };
    let clipped = [l.max(x), t.max(y), r.min(u), b.min(v)];
    if !valid(clipped) {
        return (None, Visibility::Hidden);
    }
    let visibility = if Some(clipped) == area {
        Visibility::Full
    } else {
        Visibility::Partial
    };
    let [l, t, r, b] = clipped;
    (
        Some([
            (l - x) / (u - x),
            (t - y) / (v - y),
            (r - x) / (u - x),
            (b - y) / (v - y),
        ]),
        visibility,
    )
}

/// Round absolute boundaries once, avoiding cumulative drift at 24000/1001.
/// All factors are bounded by their integer widths (64 + 32 + 32 bits).
pub fn sample_at(frame: u64, [n, d]: [u32; 2], rate: u32) -> Option<u64> {
    if n == 0 || d == 0 || rate == 0 {
        return None;
    }
    let value = u128::from(frame) * u128::from(d) * u128::from(rate);
    ((value + u128::from(n / 2)) / u128::from(n))
        .try_into()
        .ok()
}

impl Insert {
    fn check(&self) -> Result<(), &'static str> {
        if !identifier(&self.id)
            || !identifier(&self.shot)
            || !identifier(&self.version)
            || self.length == 0
            || self.start.checked_add(self.length).is_none()
            || self.crop.is_some_and(|r| !valid(r))
        {
            return Err("invalid_insert");
        }
        match &self.map {
            FrameMap::OneToOne { first } if first.checked_add(self.length - 1).is_none() => {
                Err("source_overflow")
            }
            FrameMap::Table(table) if table.len() as u64 != self.length => Err("wrong_map_length"),
            _ => Ok(()),
        }
    }

    fn offsets(&self, frame: u64, mut visit: impl FnMut(u64, u64)) {
        match &self.map {
            FrameMap::OneToOne { first } => {
                if let Some(i) = frame.checked_sub(*first)
                    && i < self.length
                {
                    visit(i, i + 1);
                }
            }
            FrameMap::Table(table) => {
                let mut i = 0;
                while i < table.len() {
                    if table[i] != frame {
                        i += 1;
                        continue;
                    }
                    let start = i;
                    while i < table.len() && table[i] == frame {
                        i += 1;
                    }
                    visit(start as u64, i as u64);
                }
            }
            FrameMap::Unknown => {}
        }
    }
}

impl Review {
    /// A valid but unresolved anchor is returned explicitly for manual review.
    /// Invalid or ambiguous manifests are rejected as a whole.
    pub fn resolve(&self) -> Result<Resolution, &'static str> {
        let a = &self.anchor;
        if self.sample_rate == 0
            || !identifier(&a.shot)
            || !identifier(&a.version)
            || a.area.is_some_and(|r| !valid(r))
            || a.only
                .as_ref()
                .is_some_and(|p| !identifier(&p.cut) || !identifier(&p.insert))
        {
            return Err("invalid_anchor_or_rate");
        }
        let mut cuts = BTreeSet::new();
        let mut hits = vec![];
        let mut unresolved = vec![];
        for cut in &self.cuts {
            if !identifier(&cut.id)
                || !cuts.insert(&cut.id)
                || sample_at(0, cut.fps, self.sample_rate).is_none()
            {
                return Err("invalid_cut");
            }
            let mut ids = BTreeSet::new();
            for entry in &cut.inserts {
                entry.check()?;
                if !ids.insert(&entry.id) {
                    return Err("duplicate_insert");
                }
                let boundary = |frame| sample_at(frame, cut.fps, self.sample_rate);
                boundary(entry.start + entry.length).ok_or("time_overflow")?;
                if a.only.as_ref().map_or(entry.shot != a.shot, |id| {
                    id.cut != cut.id || id.insert != entry.id
                }) {
                    continue;
                }
                let target = Placement {
                    cut: cut.id.clone(),
                    insert: entry.id.clone(),
                };
                let reason = if entry.shot != a.shot || entry.version != a.version {
                    Reason::SourceChanged
                } else if matches!(entry.map, FrameMap::Unknown) {
                    Reason::MapRequired
                } else {
                    let before = hits.len();
                    let (area, visibility) = transform(a.area, entry.crop);
                    entry.offsets(a.frame, |lo, hi| {
                        let frames = [entry.start + lo, entry.start + hi];
                        // Both indices are bounded by the validated insert end.
                        let samples = frames.map(|f| boundary(f).expect("checked range"));
                        hits.push(Hit {
                            target: target.clone(),
                            frames,
                            samples,
                            area,
                            visibility,
                        });
                    });
                    if hits.len() > before {
                        continue;
                    }
                    Reason::Trimmed
                };
                unresolved.push(Unresolved {
                    target: Some(target),
                    reason,
                });
            }
        }
        if hits.is_empty() && unresolved.is_empty() {
            unresolved.push(Unresolved {
                target: a.only.clone(),
                reason: Reason::Missing,
            });
        }
        Ok(Resolution { hits, unresolved })
    }
}
