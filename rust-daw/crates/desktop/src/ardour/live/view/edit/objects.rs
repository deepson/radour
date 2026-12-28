// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-03/04/08. Only explicit objects participate in an object edit.
//! Hidden layers and unrelated material inside the bounding box stay put.
use super::*;

impl Editor {
    pub(in super::super) fn objects(&self) -> Vec<String> {
        if self.track || self.id.is_empty() || self.range.is_some() {
            return vec![];
        }
        let mut ids = self.others.clone();
        ids.push(self.id.clone());
        ids
    }

    pub(super) fn focus_objects(&mut self, mut ids: Vec<String>) {
        self.clear();
        if let Some(id) = ids.pop() {
            self.id = id;
            self.others = ids;
        }
    }

    pub(super) fn focus_member(&mut self, id: &str) {
        let mut ids = self.objects();
        ids.retain(|k| k != id);
        ids.push(id.into());
        self.focus_objects(ids);
    }
}

// A drag keeps the native snapshot and visible lane order from mouse-down.
// Indices refer to this immutable snapshot, not to rows of the wave model.
pub(super) struct Group {
    regions: Arc<[AudioRegion]>,
    rows: Vec<usize>,
    lanes: Vec<String>,
    tracks: Vec<String>,
    first: i64,
    end: i64,
}
impl Group {
    fn new(regions: Arc<[AudioRegion]>, lanes: Vec<String>, ids: &[String]) -> Option<Self> {
        let keys: HashSet<_> = ids.iter().collect();
        let rows: Vec<_> = regions
            .iter()
            .enumerate()
            .filter_map(|(i, r)| keys.contains(&r.id).then_some(i))
            .collect();
        if rows.len() != ids.len() || keys.len() != ids.len() {
            return None;
        }
        let occupied: HashSet<_> = rows.iter().map(|&i| &regions[i].track_id).collect();
        let tracks: Vec<_> = lanes
            .iter()
            .filter(|id| occupied.contains(id))
            .cloned()
            .collect();
        if tracks.len() != occupied.len() {
            return None;
        }
        let first = rows.iter().map(|&i| regions[i].start).min()?;
        let end = rows
            .iter()
            .map(|&i| regions[i].start + regions[i].length)
            .max()?;
        Some(Self {
            regions,
            rows,
            lanes,
            tracks,
            first,
            end,
        })
    }
    fn members(&self) -> impl Iterator<Item = &AudioRegion> {
        self.rows.iter().map(|&i| &self.regions[i])
    }
    pub(super) fn span(&self) -> (i64, i64) {
        (self.first, self.end)
    }
}
impl Live {
    pub(in super::super) fn select_objects(&mut self, ids: Vec<String>) -> Result<(), String> {
        if self.gesture.is_some() {
            return Err(crate::tr("Завершите жест").into());
        }
        let audible = self.audio_ids();
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        let requested: HashSet<_> = ids.iter().collect();
        if ids.is_empty() || ids.len() > 256 || requested.len() != ids.len() {
            return Err(crate::tr("Выберите от 1 до 256 разных регионов").into());
        }
        let found: Vec<_> = s
            .regions
            .iter()
            .filter(|r| requested.contains(&r.id) && audible.contains(&r.track_id))
            .collect();
        if found.len() != ids.len() {
            return Err(crate::tr("Нужны видимые аудиодорожки").into());
        }
        let focus = found
            .iter()
            .find(|r| Some(&r.id) == ids.last())
            .ok_or(crate::tr("Регион не найден"))?;
        let previous = (self.selected.clone(), self.edit.clone());
        self.selected = focus.track_id.clone();
        self.edit.mode(Mode::Object);
        self.edit.focus_objects(ids);
        self.selection_checkpoint(previous);
        Ok(())
    }

    pub(in super::super) fn collect_objects(&mut self, all: bool, inside: bool) {
        let Some(s) = self.state.as_ref() else { return };
        let tracks = if all {
            self.audio_ids()
        } else {
            self.audio_lanes()
        };
        let spans = self.edit.spans();
        let ids = s
            .regions
            .iter()
            .filter(|r| {
                tracks.contains(&r.track_id)
                    && (all
                        || spans.iter().any(|&(a, b)| {
                            if inside {
                                a <= r.start && r.start + r.length <= b
                            } else {
                                r.start < b && a < r.start + r.length
                            }
                        }))
            })
            .map(|r| r.id.clone())
            .collect();
        if let Err(e) = self.select_objects(ids) {
            self.status = e;
        }
    }

    pub(super) fn group(&self) -> Option<Group> {
        Group::new(
            self.state.as_ref()?.regions.clone(),
            self.audio_ids(),
            &self.edit.objects(),
        )
    }

    // Region groups are independent of RouteGroup. Bit 0 marks an explicit
    // decision, but 1 alone means that the user opted out of grouping.
    pub(super) fn expand_groups(s: &State, edit: &mut Editor) -> Result<(), &'static str> {
        let ids = edit.objects();
        let groups: HashSet<_> = ids
            .iter()
            .filter_map(|id| s.shapes.get(id).map(|h| h.rgroup))
            .filter(|g| *g > 1 && *g & 1 == 1)
            .collect();
        if groups.is_empty() {
            return Ok(());
        }
        let mut extra = Vec::new();
        for r in s.regions.iter() {
            if !ids.contains(&r.id)
                && s.shapes
                    .get(&r.id)
                    .is_some_and(|h| groups.contains(&h.rgroup))
            {
                if ids.len() + extra.len() >= 256 {
                    return Err(crate::tr("В группе больше 256 регионов"));
                }
                extra.push(r.id.clone())
            }
        }
        edit.others.extend(extra);
        Ok(())
    }
    pub(in super::super) fn link_regions(&mut self, group: bool) {
        let Some((tracks, regions)) = self.region_address() else {
            self.status = crate::tr("Выберите регионы на видимых аудиодорожках").into();
            return;
        };
        if group && regions.len() < 2 {
            self.status = crate::tr("Выберите минимум две области с Ctrl").into();
            return;
        }
        if self.waiting {
            return;
        }
        self.send(Action::Clip(json!({"op":"clip.objects","mode":if group{"group"}else{"ungroup"},"regions":regions,"tracks":tracks})));
        if !group && self.waiting {
            self.ungrouping = Some(regions)
        }
    }
    pub(in super::super) fn region_address(&self) -> Option<(Vec<String>, Vec<String>)> {
        Some((self.group()?.tracks, self.edit.objects()))
    }
    pub(super) fn group_action(&mut self, op: Op) {
        let Some(g) = self.group() else {
            self.status = crate::tr("Проверьте видимость выбранных дорожек").into();
            return;
        };
        let mut cmd = match op {
            Op::Mute => {
                json!({"op":"clip.objects","mode":if g.members().all(|r|r.muted){"unmute"}else{"mute"}})
            }
            Op::Erase => json!({"op":"clip.objects","mode":"delete"}),
            Op::Opacity => json!({"op":"clip.objects","mode":"toggle_opaque"}),
            Op::Invert => json!({"op":"clip.objects","mode":"invert"}),
            Op::Adjust(db) if db != 0. => json!({"op":"clip.level","db":db}),
            Op::Duplicate | Op::Nudge(_) => {
                let Some(scale) = self.last_timeline else {
                    return;
                };
                let Some(src) = g.members().find(|r| r.id == self.edit.id) else {
                    return;
                };
                let Some(mut preview) = self.object_preview(src, &src.track_id, scale) else {
                    return;
                };
                let delta = match op {
                    Op::Nudge(d) => d,
                    _ => g.end - g.first,
                };
                let copy = matches!(op, Op::Duplicate);
                let id = preview.track.clone();
                let Some(cmd) = self.relocate_group(&g, &mut preview, &id, delta, copy) else {
                    self.status = crate::tr("Группа выходит за границы сессии").into();
                    return;
                };
                if !self.waiting
                    && !self.failed
                    && !self.offline
                    && !self.closing
                    && self.state.as_ref().is_some_and(|s| s.punch.is_none())
                {
                    self.send(Action::Clip(cmd));
                    if self.waiting {
                        self.pending_move = Some(preview);
                    }
                }
                return;
            }
            _ => {
                self.status = crate::tr("Для этого действия выберите один регион").into();
                return;
            }
        };
        cmd["regions"] = json!(self.edit.objects());
        cmd["tracks"] = json!(g.tracks);
        self.send(Action::Clip(cmd));
    }

    pub(super) fn group_stash(&mut self, cut: bool) {
        let Some(g) = self.group() else {
            self.status = crate::tr("Проверьте видимость выбранных дорожек").into();
            return;
        };
        self.send(Action::Clip(json!({"op":"clip.objects","tracks":g.tracks,"regions":self.edit.objects(),"mode":if cut{"cut"}else{"copy"}})));
    }

    fn object_preview(&self, r: &AudioRegion, dest: &str, scale: Scale) -> Option<Target> {
        let s = self.state.as_ref()?;
        let shape = s.shapes.get(&r.id)?.clone();
        Some(Target {
            marks: s.model.capture_marks(&shape.sources),
            peers: None,
            copy: false,
            fader: false,
            rate: s.model.rate,
            clock: s.model.clock,
            id: r.id.clone(),
            track: dest.into(),
            start: r.start,
            len: r.length,
            offset: r.offset,
            gain: r.gain,
            shape,
            scale,
        })
    }
    // Move the entire set by one time delta and one visible lane offset.
    // The destination may itself be a source of another region in the set.
    pub(super) fn relocate_group(
        &self,
        g: &Group,
        preview: &mut Target,
        dest: &str,
        delta: i64,
        copy: bool,
    ) -> Option<Value> {
        let s = self.state.as_ref()?;
        if g.first + delta < 0 || g.end + delta > s.snap.session.end {
            return None;
        }
        let lanes = &g.lanes;
        let source = &g.members().find(|r| r.id == preview.id)?.track_id;
        let shift = lanes.iter().position(|k| k == dest)? as isize
            - lanes.iter().position(|k| k == source)? as isize;
        let targets = shifted(lanes, &g.tracks, shift)?;
        let mut others = Vec::with_capacity(g.rows.len() - 1);
        for r in g.members() {
            let lane = &targets[g.tracks.iter().position(|t| t == &r.track_id)?];
            let mut item = self.object_preview(r, lane, preview.scale)?;
            if item.shape.locked {
                return None;
            }
            item.place(r.start + delta, copy, lane_fader(s, lane));
            if r.id == preview.id {
                *preview = item;
            } else {
                others.push(item);
            }
        }
        preview.set_peers(others);
        Some(
            json!({"op":"clip.relocate","regions":self.edit.objects(),"tracks":g.tracks,
            "targets":targets,"at":g.first+delta,"copy":copy}),
        )
    }

    pub(super) fn object_click(&mut self, d: &Drag, ctrl: bool, extend: bool) {
        let mut ids = d.previous.objects();
        if ctrl && ids.contains(&d.src.id) {
            let g = d.src.shape.rgroup;
            ids.retain(|id| {
                id != &d.src.id
                    && !(g > 1
                        && g & 1 != 0
                        && self
                            .state
                            .as_ref()
                            .and_then(|s| s.shapes.get(id))
                            .is_some_and(|h| h.rgroup == g))
            });
            self.edit.focus_objects(ids);
        } else if extend && !ids.is_empty() {
            if let Some(s) = &self.state
                && let Some(anchor) = s.regions.iter().find(|r| r.id == d.previous.id)
            {
                let a = anchor.start.min(d.src.start);
                let b = (anchor.start + anchor.length).max(d.src.end());
                for r in s.regions.iter() {
                    if r.track_id == d.src.track
                        && r.start < b
                        && a < r.start + r.length
                        && r.id != d.src.id
                        && !ids.contains(&r.id)
                    {
                        ids.push(r.id.clone());
                    }
                }
            }
            ids.retain(|id| id != &d.src.id);
            ids.push(d.src.id.clone());
            if ids.len() > 256 {
                self.status = crate::tr("Выберите до 256 регионов").into();
                self.edit = d.previous.clone();
                self.selected = d.previous_route.clone();
                return;
            }
            self.edit.focus_objects(ids);
        } else if !ctrl {
            self.edit.focus_objects(vec![d.src.id.clone()]);
        }
        if let Some(s) = &self.state
            && let Err(msg) = Self::expand_groups(s, &mut self.edit)
        {
            self.status = msg.into();
            self.edit = d.previous.clone();
            self.selected = d.previous_route.clone();
            return;
        }
        if let Some(s) = &self.state
            && let Some(r) = s.regions.iter().find(|r| r.id == self.edit.id)
        {
            self.selected = r.track_id.clone();
        }
        self.selection_checkpoint((d.previous_route.clone(), d.previous.clone()));
    }
}
fn shifted(lanes: &[String], occupied: &[String], shift: isize) -> Option<Vec<String>> {
    occupied
        .iter()
        .map(|id| {
            lanes
                .get(
                    lanes
                        .iter()
                        .position(|k| k == id)?
                        .checked_add_signed(shift)?,
                )
                .cloned()
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::{AudioRegion, Editor, Group, shifted};

    #[test]
    fn drag_snapshot_keeps_native_order_and_visible_track_gaps() {
        let region = |id: &str, lane: &str, start| AudioRegion {
            id: id.into(),
            track_id: lane.into(),
            start,
            length: 200,
            offset: 0,
            gain: 1.,
            muted: false,
        };
        let rows: std::sync::Arc<[_]> = [
            region("later", "c", 1_000),
            region("unrelated", "b", 0),
            region("early", "a", 100),
        ]
        .into();
        let lanes = ["a", "b", "c", "d"].map(String::from).to_vec();
        let selected = ["early", "later"].map(String::from);
        let g = Group::new(rows.clone(), lanes.clone(), &selected).unwrap();
        assert_eq!(g.span(), (100, 1_200));
        assert_eq!(
            g.members().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["later", "early"]
        );
        assert_eq!(shifted(&g.lanes, &g.tracks, 1).unwrap(), ["b", "d"]);
        assert!(Group::new(rows.clone(), lanes[..2].to_vec(), &selected).is_none());
        assert!(Group::new(rows, lanes, &["early".into(), "early".into()]).is_none());
    }

    #[test]
    fn move_by_lane_offset_without_collapsing_gaps() {
        let ids = ["a", "b", "c", "d"].map(String::from);
        let pair = [ids[0].clone(), ids[2].clone()];
        assert_eq!(shifted(&ids, &pair, 1).unwrap(), ["b", "d"]);
        assert!(shifted(&ids, &pair, -1).is_none());
        assert!(shifted(&ids, &pair, 2).is_none());
    }
    #[test]
    fn focus_changes_without_duplicate_ids() {
        let mut edit = Editor::default();
        edit.focus_objects(vec!["1".into(), "2".into()]);
        edit.focus_member("1");
        assert_eq!(edit.objects(), ["2", "1"]);
        edit.set_range(4, 8);
        assert!(edit.objects().is_empty());
    }
}
