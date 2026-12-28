// SPDX-License-Identifier: GPL-3.0-or-later
//! AUTO-03/07. Temporary lanes follow RouteTimeAxisView::show_touched_automation
//! and maybe_hide_automation. Only explicit lanes enter layout history/files.
use super::*;
use daw_control::engine;
use fx_lane::Endpoint;
use std::borrow::Cow;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Address {
    pub route: String,
    pub key: Endpoint,
}
impl Address {
    fn lookup<'a>(
        &self,
        s: &'a State,
    ) -> Option<(&'a Slot, &'a engine::Parameter, &'a engine::PluginLane)> {
        self.key
            .find(s.music.console.iter().find(|r| r.id == self.route)?)
    }
}

#[derive(Default)]
pub(super) struct Knobs {
    pub transient: Option<Address>,
    pub trails: pass_trace::Trails,
    recent: Vec<Address>,
}
impl Knobs {
    fn touch(&mut self, addr: &Address) {
        if self.recent.first() != Some(addr) {
            self.recent.retain(|a| a != addr);
            self.recent.insert(0, addr.clone());
            self.recent.truncate(32);
        }
    }
    pub fn clear_matching(&mut self, route: &str, key: Option<&Endpoint>) {
        if self
            .transient
            .as_ref()
            .is_some_and(|t| t.route == route && key.is_none_or(|k| *k == t.key))
        {
            self.transient = None;
        }
    }
}

impl Live {
    pub(super) fn temp_lane(&self, route: &str) -> Option<&Endpoint> {
        if !self.views.current.follow_knob {
            return None;
        }
        self.knobs
            .transient
            .as_ref()
            .filter(|a| a.route == route)
            .map(|a| &a.key)
    }
    pub(super) fn shown_lanes(&self, route: &str) -> Cow<'_, [Endpoint]> {
        let pinned = self.views.tracks.automation(route);
        if let Some(key) = self.temp_lane(route)
            && pinned.len() < 128
            && !pinned.contains(key)
        {
            let mut list = pinned.to_vec();
            list.push(key.clone());
            Cow::Owned(list)
        } else {
            Cow::Borrowed(pinned)
        }
    }
    pub(super) fn recent_controls(&self) -> Value {
        let Some(s) = self.state.as_ref() else {
            return json!([]);
        };
        let items:Vec<_>=self.knobs.recent.iter().filter_map(|addr|{
            let (fx,p,_)=addr.lookup(s)?;
            let key=&addr.key;
            let pinned=self.views.tracks.automation(&addr.route).contains(key);
            Some(json!({"route":addr.route,"slot":key.slot,"index":key.index,"label":p.label,"effect":fx.name,"pinned":pinned,
                  "temporary":!pinned && self.temp_lane(&addr.route)==Some(key)}))
        }).collect();
        Value::Array(items)
    }
    pub(super) fn sorted_controls(&self, route: &Strip, query: &str) -> Vec<(Endpoint, String)> {
        let mut rows = patchbay::automation_choices(route, query);
        if query.trim().is_empty() && !self.knobs.recent.is_empty() {
            let rank = |key: &Endpoint| {
                self.knobs
                    .recent
                    .iter()
                    .position(|a| a.route == route.id && a.key == *key)
            };
            rows.sort_by_key(|(key, _)| rank(key).unwrap_or(usize::MAX));
            for (key, name) in &mut rows {
                if rank(key).is_none() {
                    break;
                }
                name.insert_str(0, "↺   ");
            }
        }
        rows
    }
    pub(super) fn touched_lane(
        &mut self,
        route: &str,
        slot: &str,
        index: u32,
    ) -> Result<(), String> {
        let target = Address {
            route: route.into(),
            key: Endpoint {
                slot: slot.into(),
                index,
            },
        };
        let Some(s) = self.state.as_ref() else {
            return Err(crate::tr("Нет сессии").into());
        };
        let r = s
            .music
            .console
            .iter()
            .find(|r| r.id == route)
            .ok_or(crate::tr("Нет канала"))?;
        if target.key.find(r).is_none() {
            return Err(crate::tr("Параметр защищён или не поддерживает автоматизацию").into());
        }
        let master = r.master;
        self.knobs.touch(&target);
        if !self.views.current.follow_knob {
            return Ok(());
        }
        if self.knobs.transient.as_ref() == Some(&target) {
            return Ok(());
        }
        let pinned = self.views.tracks.automation(route);
        let explicit = pinned.contains(&target.key);
        if !explicit && pinned.len() >= 128 {
            return Err(crate::tr("Сначала скройте часть полос").into());
        }
        let old = self.knobs.transient.take();
        if let Some(a) = old
            && self
                .edit
                .curve
                .as_ref()
                .is_some_and(|c| c.matches(&a.route, &a.key))
        {
            self.edit.curve = None;
        }
        if !explicit {
            self.knobs.transient = Some(target);
        }
        if self.views.tracks.hidden(route) {
            self.channel_view(route, |l| l.visible = true);
        }
        if master && !self.views.current.timing.master
            || !matches!(self.views.current.page, Page::Editor | Page::Split)
        {
            self.change(|p| {
                if master {
                    p.timing.master = true;
                }
                if !matches!(p.page, Page::Editor | Page::Split) {
                    p.page = Page::Editor;
                }
            });
        }
        self.scroll.remeasure();
        self.choose(route);
        Ok(())
    }
    /// Only react to the leading edge of a hold. In Write mode all
    /// eligible ports can be writing without the user touching any of them.
    pub(super) fn follow_pass(&mut self, pass: &engine::FaderPass) {
        let Some(slot) = pass.slot.as_deref() else {
            return;
        };
        let Some(i) = std::iter::once(pass)
            .chain(&pass.ports)
            .filter(|p| p.held)
            .filter_map(|p| p.index)
            .find(|&i| {
                !self
                    .writing_port(&pass.track, slot, i)
                    .is_some_and(|p| p.held)
            })
        else {
            return;
        };
        self.reveal_parameter(&pass.track, slot, i, false);
    }
    pub(super) fn update_touches(&mut self, state: &State) {
        let Some(addr) = self.knobs.transient.as_ref() else {
            return;
        };
        let Some((_, _, lane)) = addr.lookup(state) else {
            self.knobs.transient = None;
            return;
        };
        // Compare committed points, never a click or an unconfirmed drag.
        if self.views.current.pin_edited
            && self.views.current.follow_knob
            && let Some((_, _, old)) = self.state.as_ref().and_then(|s| addr.lookup(s))
            && old.points != lane.points
        {
            let addr = self.knobs.transient.take().unwrap();
            self.channel_view(&addr.route, |l| {
                if !l.automation.contains(&addr.key) && l.automation.len() < 128 {
                    l.automation.push(addr.key)
                }
            });
        }
    }
}
