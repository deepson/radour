// SPDX-License-Identifier: GPL-3.0-or-later
//! Live LV2 inline images. Each watched slot must actually intersect a
//! visible clip rectangle. No timer or bitmap ever reaches the audio thread.
use super::super::Tile;
use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

const MAX_DISPLAYS: usize = 64;
const BATCH: usize = 3;
type Visible = Rc<RefCell<Vec<(String, String)>>>;

#[derive(Default)]
pub(super) struct Displays {
    visible: Visible,
    tiles: BTreeMap<String, (u64, Tile)>,
    pending: bool,
    last: Option<Instant>,
    cursor: usize,
    frames: u64,
    draws: u64,
    bytes: u64,
    pixels_bytes: u64,
}

impl Displays {
    pub fn begin(&self) {
        self.visible.borrow_mut().clear();
    }
    pub fn status(&self) -> Value {
        json!({"visible":self.visible.borrow().len(),"cached":self.tiles.len(),"frames":self.frames,"requests":self.draws,"bytes":self.bytes,"bgra_bytes":self.pixels_bytes})
    }
    pub fn total(&self, s: &State) -> usize {
        self.tiles.len()
            + s.inline
                .keys()
                .filter(|id| !self.tiles.contains_key(*id))
                .count()
    }
    pub fn reset(&mut self, old: &mut Vec<Arc<RenderImage>>) {
        old.extend(
            std::mem::take(&mut self.tiles)
                .into_values()
                .map(|(_, (img, _))| img),
        );
        self.begin();
        self.pending = false;
        self.last = None;
    }
    pub fn accept(
        &mut self,
        tiles: Vec<(String, u64, Tile, usize)>,
        old: &mut Vec<Arc<RenderImage>>,
    ) -> bool {
        self.pending = false;
        let mut changed = false;
        let visible = self.visible.borrow();
        for (id, seq, img, bytes) in tiles {
            if !visible.iter().any(|(_, slot)| slot == &id) {
                continue;
            }
            if !self.tiles.contains_key(&id) && self.tiles.len() >= MAX_DISPLAYS {
                let Some(key) = self
                    .tiles
                    .keys()
                    .find(|k| !visible.iter().any(|(_, slot)| slot == *k))
                    .cloned()
                else {
                    continue;
                };
                old.push(self.tiles.remove(&key).unwrap().1.0);
            }
            self.bytes += bytes as u64;
            self.pixels_bytes += (208. * img.1).round() as u64 * 208 * 4;
            if let Some((_, (prior, _))) = self.tiles.insert(id, (seq, img)) {
                old.push(prior);
            }
            self.frames += 1;
            changed = true;
        }
        changed
    }
    pub fn poll(&mut self, s: &State, tx: &SyncSender<Action>) {
        let t = &s.snap.session.transport;
        if self.pending || s.punch.is_some() || s.midi_take.is_some() || t.exporting() {
            return;
        }
        let visible = self.visible.borrow();
        let size = visible.len();
        if size == 0 {
            return;
        }
        let span = if t.rolling || t.adjusting { 55 } else { 245 };
        if self
            .last
            .is_some_and(|at| at.elapsed() < Duration::from_millis(span))
        {
            return;
        }
        let n = size.min(BATCH);
        let mut query = Vec::with_capacity(n);
        for i in 0..n {
            let (r, k) = &visible[(self.cursor + i) % size];
            let seq = self.tiles.get(k).map_or(0, |(seq, _)| *seq);
            query.push((r.clone(), k.clone(), seq));
        }
        if tx
            .try_send(Action::Displays(s.snap.version.revision, query))
            .is_ok()
        {
            self.cursor = (self.cursor + n) % size;
            self.pending = true;
            self.last = Some(Instant::now());
            self.draws += 1;
        }
    }
    pub fn get<'a>(&'a self, s: &'a State, key: &str) -> Option<&'a Tile> {
        self.tiles
            .get(key)
            .map(|(_, tile)| tile)
            .or_else(|| s.inline.get(key))
    }
    pub fn watch(&self, area: Div, r: &Strip, slot: &Slot) -> Div {
        if !slot.inline_display || !slot.enabled {
            return area;
        }
        let ids = (r.id.clone(), slot.id.clone());
        let visible = self.visible.clone();
        area.relative().child(
            canvas(
                move |bounds, window, _| {
                    if !bounds.intersects(&window.content_mask().bounds) {
                        return;
                    }
                    let mut list = visible.borrow_mut();
                    if list.len() < MAX_DISPLAYS && !list.contains(&ids) {
                        list.push(ids);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}
