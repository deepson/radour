// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-03/04/05. Immutable native control data shared by the UI and PCM worker.
use super::*;
pub(super) use daw_lab_audio::automation::{Curve, gain, position};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shape {
    pub name: String,
    pub tags: String,
    pub rgroup: u64,
    pub effects: usize,
    pub sources: Vec<String>,
    pub locked: bool,
    pub position_locked: bool,
    pub sync: Option<i64>,
    pub limit: i64,
    pub layer: u32,
    pub opaque: bool,
    pub inverse: [Option<Arc<Curve>>; 2],
    pub fade_in: Arc<Curve>,
    pub fade_out: Arc<Curve>,
    pub env: Arc<Curve>,
    pub in_on: bool,
    pub out_on: bool,
    pub enabled: bool,
    pub fades: bool,
    pub show_fades: bool,
    pub fader: Option<(i64, Arc<Curve>)>,
    // View-only automation projected in absolute project samples, including a drag.
    pub trim: Option<(i64, Arc<Curve>)>,
}
impl Shape {
    pub fn fade_handles(&self) -> bool {
        self.fades && self.show_fades
    }
    pub fn snapshot(&self, r: &AudioRegion) -> Value {
        json!({"region":r.id,"track":r.track_id,"start":r.start,"length":r.length,"offset":r.offset,
            "gain":r.gain,"muted":r.muted,"name":self.name,"tags":self.tags,"rgroup":self.rgroup,"effects":self.effects,"sources":self.sources,"locked":self.locked,
            "position_locked":self.position_locked,"sync":self.sync,"layer":self.layer,"opaque":self.opaque,"inverse_in":self.inverse[0].as_deref(),"inverse_out":self.inverse[1].as_deref(),
            "limit":self.limit,"fade_in":self.fade_in.as_ref(),"fade_out":self.fade_out.as_ref(),
            "env":self.env.as_ref(),"in_on":self.in_on,"out_on":self.out_on,"enabled":self.enabled,"fades":self.fades,"show_fades":self.show_fades})
    }
    pub fn affects(&self, start: i64, end: i64, len: i64) -> bool {
        self.fader.is_some()
            || self.trim.is_some()
            || self.enabled
            || self.fades
                && ((self.in_on && start < self.fade_in.len())
                    || (self.out_on && end > len - self.fade_out.len()))
    }
    #[cfg(test)]
    pub fn factor(&self, t: i64, len: i64) -> f32 {
        let mut v = if self.enabled { self.env.at(t) } else { 1. };
        if self.fades {
            if self.in_on && t < self.fade_in.len() {
                v *= self.fade_in.at(t);
            }
            if self.out_on && t >= len - self.fade_out.len() {
                v *= self.fade_out.at(t - (len - self.fade_out.len()));
            }
        }
        if let Some((start, trim)) = &self.trim {
            v *= trim.at(*start + t);
        }
        if let Some((start, fader)) = &self.fader {
            v *= fader.at(*start + t);
        }
        v as f32
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lane {
    pub curve: Arc<Curve>,
    pub enabled: bool,
    pub editable: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct Parent {
    pub id: String,
    pub name: String,
    pub tags: String,
    pub captured_for: String,
    pub channels: u32,
    pub sources: Vec<String>,
    pub length: i64,
}
#[derive(Default, PartialEq)]
pub(super) struct Map {
    pub parents: Vec<Parent>,
    pub rendered: HashMap<String, String>,
    pub lanes: HashMap<String, Lane>,
    regions: HashMap<String, Arc<Shape>>,
}
impl std::ops::Deref for Map {
    type Target = HashMap<String, Arc<Shape>>;
    fn deref(&self) -> &Self::Target {
        &self.regions
    }
}

// Also accepts shape_rows = 1 tuples. Keep this field order in sync
// with tools/lab/engine/clips.inc.h and test_capture_shapes.py.
#[derive(Deserialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct Row {
    track: String,
    start: i64,
    id: String,
    name: String,
    tags: String,
    #[serde(default)]
    rgroup: u64,
    effects: usize,
    limit: i64,
    sources: Vec<String>,
    locked: bool,
    #[serde(default)]
    position_locked: bool,
    sync: Option<i64>,
    layer: u32,
    opaque: bool,
    inverse_in: Option<usize>,
    inverse_out: Option<usize>,
    fade_in: usize,
    fade_out: usize,
    env: usize,
    in_on: bool,
    out_on: bool,
    enabled: bool,
}

pub(super) fn load(engine: &mut Engine, v: &engine::Version) -> DawResult<Arc<Map>> {
    #[derive(Deserialize)]
    struct LaneData {
        track: String,
        curve: usize,
        enabled: bool,
        editable: bool,
    }
    #[derive(Deserialize)]
    struct Page {
        #[serde(default)]
        rendered: HashMap<String, String>,
        lanes: Vec<LaneData>,
        rows: Vec<Row>,
        curves: Vec<Curve>,
        fades: bool,
        #[serde(default)]
        show_fades: Option<bool>,
        more: bool,
    }
    let mut map = Map::default();
    let mut first = 0;
    loop {
        let page: Page = engine.clip_shape_page(v, first)?;
        if page.more && page.rows.is_empty() {
            return Err(crate::tr("Пустая страница регионов").into());
        }
        first += page.rows.len();
        map.rendered.extend(page.rendered);
        let data: Vec<_> = page.curves.into_iter().map(Arc::new).collect();
        let get = |i: usize| {
            data.get(i)
                .cloned()
                .ok_or(crate::tr("Отсутствует кривая региона"))
        };
        for lane in page.lanes {
            map.lanes.insert(
                lane.track,
                Lane {
                    curve: get(lane.curve)?,
                    enabled: lane.enabled,
                    editable: lane.editable,
                },
            );
        }
        for r in page.rows {
            map.regions.insert(
                r.id,
                Arc::new(Shape {
                    name: r.name,
                    tags: r.tags,
                    rgroup: r.rgroup,
                    effects: r.effects,
                    limit: r.limit,
                    sources: r.sources,
                    locked: r.locked,
                    position_locked: r.position_locked,
                    sync: r.sync,
                    layer: r.layer,
                    opaque: r.opaque,
                    inverse: [
                        r.inverse_in.map(get).transpose()?,
                        r.inverse_out.map(get).transpose()?,
                    ],
                    fade_in: get(r.fade_in)?,
                    fade_out: get(r.fade_out)?,
                    env: get(r.env)?,
                    in_on: r.in_on,
                    out_on: r.out_on,
                    enabled: r.enabled,
                    fades: page.fades,
                    show_fades: page.show_fades.unwrap_or(true),
                    trim: None,
                    fader: map
                        .lanes
                        .get(&r.track)
                        .filter(|l| l.enabled && !l.curve.points.is_empty())
                        .map(|l| (r.start, l.curve.clone())),
                }),
            );
        }
        if !page.more {
            break;
        }
    }
    #[derive(Deserialize)]
    struct Sources {
        rows: Vec<Parent>,
        more: bool,
    }
    loop {
        let page: Sources = serde_json::from_value(engine.source_page(v, map.parents.len())?)?;
        if page.more && page.rows.is_empty() {
            return Err(crate::tr("Пустая страница источников").into());
        }
        map.parents.extend(page.rows);
        if !page.more {
            return Ok(Arc::new(map));
        }
    }
}
impl Map {
    pub fn verify(&self, other: &Self) -> DawResult<()> {
        for (id, a) in &self.lanes {
            if !other
                .lanes
                .get(id)
                .is_some_and(|b| a.enabled == b.enabled && a.curve.same(&b.curve, false))
            {
                return Err(crate::i18n::message(
                    "Не совпадает автоматизация фейдера {id}",
                    &[format_args!("{id}")],
                )
                .into());
            }
        }
        for (id, a) in &self.regions {
            let b = other
                .get(id)
                .ok_or(crate::tr("Нет региона после открытия"))?;
            if a.in_on != b.in_on
                || a.out_on != b.out_on
                || a.enabled != b.enabled
                || a.fades != b.fades
                || a.show_fades != b.show_fades
            {
                return Err(crate::i18n::message(
                    "Не совпадает включение фейдов или огибающей региона {id}",
                    &[format_args!("{id}")],
                )
                .into());
            }
            for (field, left, right, env) in [
                (crate::tr("начальный фейд"), &a.fade_in, &b.fade_in, false),
                (crate::tr("конечный фейд"), &a.fade_out, &b.fade_out, false),
                (crate::tr("огибающая"), &a.env, &b.env, true),
            ] {
                if !left.same(right, env) {
                    return Err(crate::i18n::message("Не совпадает {field} региона {id}. Точек до сохранения {}, после открытия {}", &[format_args!("{field}"),format_args!("{id}"),format_args!("{}",left.points.len()),format_args!("{}",right.points.len())]).into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;
    #[test]
    fn named_and_positional_rows_preserve_channels_locks_and_each_fade() {
        let named = json!({
            "track":"A","start":17,"id":"B","name":"Дубль","tags":"L",
            "rgroup":u64::MAX,"effects":3,"limit":1000,"sources":["41","42"],
            "locked":false,"position_locked":true,"sync":20,"layer":6,"opaque":true,
            "inverse_out":3,"fade_in":4,"fade_out":5,"env":6,
            "in_on":false,"out_on":true,"enabled":false
        });
        let mut packed = json!([
            "A",
            17,
            "B",
            "Дубль",
            "L",
            u64::MAX,
            3,
            1000,
            ["41", "42"],
            false,
            true,
            20,
            6,
            true,
            null,
            3,
            4,
            5,
            6,
            false,
            true,
            false
        ]);
        assert_eq!(
            serde_json::from_value::<Row>(named).unwrap(),
            serde_json::from_value::<Row>(packed.clone()).unwrap()
        );
        packed.as_array_mut().unwrap().remove(14);
        assert!(serde_json::from_value::<Row>(packed).is_err());
    }
}
