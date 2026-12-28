// SPDX-License-Identifier: GPL-3.0-or-later
//! UX-07. Editor::save_visual_state and goto_visual_state in
//! gtk2_ardour/editor_ops.cc. Slots belong to this session directory.
use super::*;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 12 * 1024 * 1024;
const NAME: &str = ".dawlab-editor-views.json";

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Position {
    left: i64,
    lane: Option<String>,
    row: usize,
    offset: f32,
}
impl Position {
    pub(super) fn restore(self, live: &mut Live) {
        live.camera.scroll(self.left);
        live.camera.anchor(self.left, 0.);
        live.reveal_lane.take();
        if let Some(state) = live.state.as_ref() {
            let ids = live.lane_ids(state);
            if live.scroll.item_count() != ids.len() {
                live.scroll.reset(ids.len());
            }
            if !ids.is_empty() {
                let item_ix = ids
                    .iter()
                    .position(|id| self.lane.as_ref() == Some(id))
                    .unwrap_or(self.row.min(ids.len() - 1));
                live.scroll.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: px(self.offset),
                });
            }
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    origin: Position,
    span: i64,
    samples_per_pixel: u32,
    zoom: u32,
    zoom_quarters: u8,
    height: u16,
    heights: bool,
    master: bool,
    tracks: Tracks,
}
impl Slot {
    fn layout(&self, mut p: Layout) -> Layout {
        p.zoom = self.zoom;
        p.zoom_quarters = self.zoom_quarters;
        p.timing.samples_per_pixel = self.samples_per_pixel;
        p.height = self.height;
        p.timing.master = self.master;
        p.timing.heights = self.heights;
        p
    }
    fn valid(&self) -> bool {
        (0..=i64::MAX / 4).contains(&self.origin.left)
            && self.span > 0
            && self.origin.row <= 100000
            && self
                .origin
                .lane
                .as_ref()
                .is_none_or(|id| !id.is_empty() && id.len() <= 128)
            && (0.0..=100000.).contains(&self.origin.offset)
            && self.layout(Layout::default()).valid_geometry()
            && self.tracks.valid()
    }
    fn lanes(&self, current: &Tracks, s: &State) -> Tracks {
        let mut next = Tracks::default();
        for r in s.music.console.iter().filter(|r| !r.master) {
            let mut lane = self.tracks.0.get(&r.id).cloned().unwrap_or_default();
            // The editor never recalls mixer widths. Deleted inserts cannot
            // leave an orphaned automation lane in a restored view.
            lane.narrow = current.narrow(&r.id);
            lane.automation.retain(|e| e.find(r).is_some());
            if lane != Lane::default() {
                next.0.insert(r.id.clone(), lane);
            }
        }
        next
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Presets {
    slots: [Option<Slot>; 12],
    #[serde(skip)]
    blocked: bool,
}
impl Presets {
    fn read(path: &Path) -> io::Result<Self> {
        let meta = match path.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(io::Error::other(crate::tr("Файл видов редактора")));
        }
        let data: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        if data.slots.iter().flatten().any(|v| !v.valid()) {
            return Err(io::Error::other(crate::tr("Параметры вида")));
        }
        Ok(data)
    }
    fn write(&mut self, path: &Path, index: usize, next: Option<Slot>) -> io::Result<()> {
        if self.blocked || Self::read(path)?.slots != self.slots {
            return Err(io::Error::other(crate::tr(
                "Файл изменён или повреждён. Откройте копию заново",
            )));
        }
        if next.as_ref().is_some_and(|s| !s.valid()) {
            return Err(io::Error::other(crate::tr("Недопустимый вид")));
        }
        let old = std::mem::replace(&mut self.slots[index], next);
        let result = (|| -> io::Result<()> {
            let bytes = serde_json::to_vec(self)?;
            if bytes.len() as u64 > MAX_BYTES {
                return Err(io::Error::other(crate::tr(
                    "Слишком много данных о дорожках",
                )));
            }
            let mut f = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            f.write_all(&bytes)?;
            f.persist(path)?;
            Ok(())
        })();
        if result.is_err() {
            self.slots[index] = old;
        }
        result
    }
    pub(super) fn status(&self) -> Value {
        Value::Array(self.slots.iter().enumerate().filter_map(|(i,slot)|{
            slot.as_ref().map(|s|json!({"slot":i+1,"start":s.origin.left,"span":s.span,"top":s.origin.lane}))
        }).collect())
    }
}
fn file(s: &State) -> PathBuf {
    s.model.file.with_file_name(NAME)
}

impl Live {
    pub(super) fn load_presets(&mut self, s: &State) {
        self.views.presets = Presets::read(&file(s)).unwrap_or_else(|_| {
            self.status = crate::tr("Не удалось загрузить сохранённые виды редактора").into();
            Presets {
                blocked: true,
                ..Default::default()
            }
        });
    }
    pub(super) fn editor_position(&self) -> Position {
        let top = self.scroll.logical_scroll_top();
        let row = top.item_ix;
        let lane = self
            .state
            .as_ref()
            .and_then(|s| self.lane_ids(s).get(row).cloned());
        Position {
            left: self.camera.start,
            lane,
            row,
            offset: f32::from(top.offset_in_item).max(0.),
        }
    }
    pub(in super::super) fn has_editor_view(&self, n: usize) -> bool {
        (1..=12).contains(&n) && self.views.presets.slots[n - 1].is_some()
    }
    pub(in super::super) fn editor_view(&mut self, n: usize, action: &str) -> Result<(), String> {
        if !(1..=12).contains(&n) {
            return Err(crate::tr("Укажите вид 1…12").into());
        }
        if self.views.presets.blocked {
            return Err(crate::tr("Файл видов редактора повреждён").into());
        }
        if self.gesture.is_some() {
            return Err(crate::tr("Завершите перетаскивание").into());
        }
        let p = self.views.current;
        if action != "clear" && !matches!(p.page, Page::Editor | Page::Split) {
            return Err(crate::tr("Откройте редактор").into());
        }
        let s = self.state.as_ref().ok_or(crate::tr("Нет сессии"))?;
        match action {
            "save" | "clear" => {
                let save = action == "save";
                if !save && !self.has_editor_view(n) {
                    return Err(crate::i18n::message(
                        "Вид {n} не сохранён",
                        &[format_args!("{n}")],
                    ));
                }
                let value = save.then(|| Slot {
                    origin: self.editor_position(),
                    span: self.camera.span(),
                    samples_per_pixel: p.timing.samples_per_pixel,
                    zoom: p.zoom,
                    zoom_quarters: p.zoom_quarters,
                    height: p.height,
                    heights: p.timing.heights,
                    master: p.timing.master,
                    tracks: self.views.tracks.clone(),
                });
                self.views
                    .presets
                    .write(&file(s), n - 1, value)
                    .map_err(|e| {
                        crate::i18n::message(
                            "Не удалось записать вид · {e}",
                            &[format_args!("{e}")],
                        )
                    })?;
                self.status = if save {
                    crate::i18n::message(
                        "Вид {n} сохранён · F{n}",
                        &[format_args!("{n}"), format_args!("{n}")],
                    )
                } else {
                    crate::i18n::message("Вид {n} очищен", &[format_args!("{n}")])
                };
            }
            "recall" => {
                let slot = self.views.presets.slots[n - 1].as_ref().ok_or_else(|| {
                    crate::i18n::message("Вид {n} не сохранён", &[format_args!("{n}")])
                })?;
                let next = slot.layout(p);
                let tracks = slot.lanes(&self.views.tracks, s);
                let pos = slot.origin.clone();
                let before = self.editor_position();
                if next != p || tracks != self.views.tracks || before != pos {
                    let old = std::mem::replace(&mut self.views.tracks, tracks);
                    self.views.current = next;
                    self.views.remember_at(p, old, Some(before));
                    self.last_zoom = Some(navigation::Snapshot::new(p, self.camera.start));
                    self.status = crate::i18n::message(
                        "Вид {n} · Ctrl+Alt+Z для отмены",
                        &[format_args!("{n}")],
                    );
                    self.save_tracks();
                    self.save_view();
                    pos.restore(self);
                }
            }
            _ => return Err(crate::tr("Действие с видом редактора").into()),
        }
        Ok(())
    }
    pub(in super::super) fn editor_view_command(&mut self, n: usize, action: &str) {
        if let Err(message) = self.editor_view(n, action) {
            self.status = message;
        }
        self.menu = None;
        self.floating = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{Lane, Layout, NAME, Page, Position, Presets, Slot, Tracks, Views};
    use serde_json::json;
    fn slot() -> Slot {
        Slot {
            origin: Position {
                left: 1234,
                lane: Some("213".into()),
                row: 1,
                offset: 12.5,
            },
            span: 385440,
            samples_per_pixel: 250,
            zoom: 2,
            zoom_quarters: 1,
            height: 210,
            heights: true,
            master: false,
            tracks: Tracks::default(),
        }
    }
    #[test]
    fn slots_survive_reload_without_overwriting_other_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        let mut a = Presets::read(&path).unwrap();
        let mut b = Presets::read(&path).unwrap();
        a.write(&path, 11, Some(slot())).unwrap();
        assert!(b.write(&path, 2, Some(slot())).is_err());
        assert_eq!(b.status(), json!([]));
        let disk = Presets::read(&path).unwrap();
        assert!(disk.slots == a.slots);
        let original = std::fs::read(&path).unwrap();
        let mut bad = slot();
        bad.zoom = 0;
        assert!(a.write(&path, 11, Some(bad)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        a.write(&path, 11, None).unwrap();
        assert_eq!(Presets::read(&path).unwrap().status(), json!([]));
    }
    #[test]
    fn slots_refuse_bad_geometry_and_corrupt_files() {
        let mut s = slot();
        s.origin.offset = -1.;
        assert!(!s.valid());
        s.origin.offset = 0.;
        s.tracks.0.insert(
            "213".into(),
            Lane {
                height: u16::MAX,
                ..Default::default()
            },
        );
        assert!(!s.valid());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        std::fs::write(&path, b"broken").unwrap();
        assert!(Presets::read(&path).is_err());
        assert!(Presets::default().write(&path, 1, Some(slot())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"broken");
    }
    #[test]
    fn view_history_reverses_position_only_recall() {
        let mut views = Views::default();
        views.remember_at(views.current, views.tracks.clone(), Some(slot().origin));
        let original = views.step_at(false, Position::default()).unwrap().unwrap();
        assert!(original == slot().origin);
        assert!(views.step_at(true, original).unwrap() == Some(Position::default()));
        assert!(!views.has_step(true));
        let layout = Layout {
            mini_seconds: 300,
            page: Page::Split,
            ..Layout::default()
        };
        let restored = slot().layout(layout);
        assert_eq!(restored.mini_seconds, 300);
        assert_eq!(restored.page, Page::Split);
        assert_eq!(restored.timing.samples_per_pixel, 250);
    }
}
