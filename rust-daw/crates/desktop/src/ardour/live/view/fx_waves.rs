// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-06/07. Lazy display of the isolated output of a region's own processors.
//! One worker request at a time. Never use a result across an edit or a reopen.
use super::super::{
    Session,
    engine::Version,
    fx_wave::{Reply, Request},
};
use super::*;
use crate::ardour::model::{Region, Source};
use serde_json::{Value, json};
use std::time::Instant;

const MAX_BYTES: u64 = 64 << 20;
const MAX_REGIONS: usize = 32;
const IDLE: Duration = Duration::from_millis(450);

struct Rendered {
    _dir: tempfile::TempDir,
    region: Region,
    last: u64,
}
#[derive(Default)]
pub(super) struct Cache {
    version: Option<Version>,
    // Row numbers are valid only in the frame's immutable model. Do not
    // clone IDs and session versions for requests discarded on every paint.
    request_model: std::sync::Weak<Session>,
    requested: Vec<usize>,
    frame: u64,
    block_size: u32,
    pending: Option<String>,
    ready: std::collections::BTreeMap<String, Rendered>,
    skipped: std::collections::BTreeMap<String, String>,
    bytes: u64,
    idle: Option<Instant>,
}

fn enabled(p: Layout) -> bool {
    !p.raw_wave && !p.hide_fx_waves
}

fn pcm_bytes(r: &Region) -> u64 {
    r.frames.saturating_mul(4 * r.channels.len() as u64)
}

impl Cache {
    fn matches(&self, s: &State) -> bool {
        self.version.as_ref() == Some(&s.snap.version)
            && self.block_size == s.snap.session.block_size
    }
    pub(super) fn status(&self, s: Option<&State>, p: Layout) -> Value {
        let mut status =
            json!({"enabled":!p.hide_fx_waves,"active":enabled(p),"ready":[],"skipped":{}});
        if enabled(p) && s.is_some_and(|s| self.matches(s)) {
            status["ready"] = json!(self.ready.keys().collect::<Vec<_>>());
            status["skipped"] = json!(&self.skipped);
            status["pending"] = json!(&self.pending);
            status["bytes"] = json!(self.bytes);
            status["block_size"] = json!(self.block_size);
        }
        status
    }
    pub(super) fn begin(&mut self, s: &State, p: Layout) {
        self.requested.clear();
        self.frame += 1;
        if !enabled(p) {
            return;
        }
        if !self.matches(s) {
            *self = Self {
                version: Some(s.snap.version.clone()),
                block_size: s.snap.session.block_size,
                idle: Some(Instant::now()),
                ..Default::default()
            };
        }
        self.request_model = Arc::downgrade(&s.model);
    }
    pub(super) fn source(&mut self, s: &State, r: &Region) -> Option<&Region> {
        if !self.matches(s) {
            return None;
        }
        if let Some(item) = self.ready.get_mut(&r.id) {
            item.last = self.frame;
            return Some(&item.region);
        }
        if self.pending.is_none()
            && self.requested.len() < MAX_REGIONS
            && !self.skipped.contains_key(&r.id)
        {
            let bytes = pcm_bytes(r);
            if !(1..=2).contains(&r.channels.len())
                || r.frames > u64::from(s.model.rate) * 30
                || bytes > 11_520_000
            {
                self.skipped.insert(r.id.clone(), "preview_limit".into());
            } else if let Some(row) = s.region_index.row(&r.id) {
                self.requested.push(row);
            }
        }
        None
    }
    // Choose after the entire frame has marked its visible entries. A large
    // clip must not evict files if it still cannot fit, or block smaller ones.
    fn dispatch(&mut self, model: &Arc<Session>, send: impl FnOnce(Request) -> bool) {
        if self.pending.is_some() || self.requested.is_empty() {
            return;
        }
        let Some(version) = &self.version else { return };
        if !self.request_model.ptr_eq(&Arc::downgrade(model)) {
            self.requested.clear();
            return;
        }
        let mut available = MAX_BYTES;
        let mut visible = 0;
        for r in self.ready.values().filter(|r| r.last == self.frame) {
            available -= pcm_bytes(&r.region);
            visible += 1;
        }
        let candidate = self
            .requested
            .iter()
            .filter_map(|&row| model.regions.get(row))
            .find(|r| pcm_bytes(r) <= available);
        let Some(region) = candidate.filter(|_| visible < MAX_REGIONS) else {
            // Nothing can fit until a new viewport marks another set visible.
            self.requested.clear();
            return;
        };
        let request = Request {
            version: version.clone(),
            block_size: self.block_size,
            region: region.id.clone(),
            frames: region.frames,
            channels: region.channels.len(),
        };
        if !send(request) {
            return;
        }
        // Admission above proves enough non-visible files can be released.
        // Leave them all in place on backpressure from the control thread.
        let bytes = pcm_bytes(region);
        while self.ready.len() >= MAX_REGIONS || bytes > MAX_BYTES - self.bytes {
            let Some((id, _)) = self
                .ready
                .iter()
                .filter(|(_, r)| r.last != self.frame)
                .min_by_key(|(_, r)| r.last)
            else {
                break;
            };
            let id = id.clone();
            if let Some(old) = self.ready.remove(&id) {
                self.bytes -= pcm_bytes(&old.region);
            }
        }
        self.pending = Some(region.id.clone());
        self.requested.clear();
    }
    pub(super) fn accept(&mut self, reply: Reply, s: Option<&State>) {
        let Some(s) = s else { return };
        let task = reply.request;
        if !self.matches(s)
            || task.version != s.snap.version
            || task.block_size != self.block_size
            || self.pending.as_ref() != Some(&task.region)
        {
            return;
        }
        self.pending = None;
        self.idle = Some(Instant::now());
        let dir = match reply.file {
            Ok(dir) => dir,
            Err(e) => {
                self.skipped.insert(task.region, e);
                return;
            }
        };
        let Some(mut region) = s
            .region_index
            .row(&task.region)
            .and_then(|row| s.model.regions.get(row))
            .filter(|r| {
                r.id == task.region && r.frames == task.frames && r.channels.len() == task.channels
            })
            .cloned()
        else {
            return;
        };
        region.offset = 0;
        region.state.gain = 1.;
        region.channels = (0..task.channels)
            .map(|j| Source {
                file: dir.path().join("display.wav"),
                channel: j as u16,
                gain: 1.,
            })
            .collect();
        self.bytes += task.frames * task.channels as u64 * 4;
        self.ready.insert(
            task.region,
            Rendered {
                _dir: dir,
                region,
                last: self.frame,
            },
        );
    }
}
impl Live {
    pub(super) fn poll_fx_waves(&mut self) {
        let cache = &mut self.fx_waves;
        let s = self.state.as_deref();
        if !enabled(self.views.current)
            || self.closing
            || self.failed
            || self.offline
            || s.is_none_or(|s| !cache.matches(s))
        {
            if cache.version.is_some() {
                *cache = Cache::default()
            }
            return;
        }
        let Some(s) = s else { return };
        let t = &s.snap.session.transport;
        if self.waiting
            || self.arming
            || self.gesture.is_some()
            || self.seeking.is_some()
            || self.pending_shape.is_some()
            || self.pending_move.is_some()
            || s.punch.is_some()
            || t.record_enabled
            || !t.stopped
            || t.exporting()
        {
            cache.idle = Some(Instant::now());
            return;
        }
        if cache.pending.is_none() && cache.idle.is_some_and(|t| t.elapsed() >= IDLE) {
            cache.dispatch(&s.model, |task| {
                self.tx.try_send(Action::FxWave(task)).is_ok()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cache, MAX_BYTES, MAX_REGIONS, Rendered, Version, pcm_bytes};
    use crate::ardour::live::region_index;
    use std::sync::Arc;

    #[test]
    fn fx_queue_skips_an_oversize_head_and_preserves_files_on_backpressure() {
        let (_dir, mut model) = region_index::fixture(10);
        let mib = 1 << 20;
        // Six visible 10 MiB files, one reusable 3 MiB file and two requests.
        for (r, size) in Arc::make_mut(&mut model)
            .regions
            .iter_mut()
            .zip([10, 10, 10, 10, 10, 10, 3, 8, 1, 4])
        {
            r.frames = size * mib / 4;
        }
        let mut cache = Cache {
            version: Some(Version {
                instance: "test".into(),
                revision: 1,
            }),
            block_size: 256,
            frame: 2,
            request_model: Arc::downgrade(&model),
            ..Cache::default()
        };
        for (i, r) in model.regions.iter().take(7).enumerate() {
            cache.ready.insert(
                r.id.clone(),
                Rendered {
                    _dir: tempfile::tempdir().unwrap(),
                    region: r.clone(),
                    last: if i < 6 { 2 } else { 1 },
                },
            );
            cache.bytes += pcm_bytes(r);
        }
        cache.requested = vec![7, 8];
        cache.dispatch(&model, |task| {
            assert_eq!(task.region, "r8");
            true
        });
        assert_eq!(cache.pending.as_deref(), Some("r8"));
        assert_eq!(cache.ready.len(), 7);
        assert_eq!(cache.bytes, 63 * mib);
        cache.pending = None;
        cache.requested = vec![7];
        cache.dispatch(&model, |_| panic!("no room for 8 MiB"));
        assert_eq!(cache.ready.len(), 7);
        cache.requested = vec![9];
        cache.dispatch(&model, |_| false);
        assert_eq!(cache.bytes, 63 * mib);
        assert!(cache.pending.is_none());
        assert_eq!(cache.requested, [9]);
        cache.dispatch(&model, |task| task.region == "r9");
        assert_eq!(cache.pending.as_deref(), Some("r9"));
        assert_eq!(cache.bytes + 4 * mib, MAX_BYTES);
        assert!(!cache.ready.contains_key("r6"));
        assert_eq!(cache.ready.len(), 6);
    }

    #[test]
    fn fx_requests_never_cross_models_or_evict_a_full_visible_set() {
        let (_dir, model) = region_index::fixture(MAX_REGIONS + 2);
        let mut cache = Cache {
            version: Some(Version {
                instance: "test".into(),
                revision: 1,
            }),
            request_model: Arc::downgrade(&model),
            block_size: 256,
            requested: vec![MAX_REGIONS],
            ..Cache::default()
        };
        let mut other = model.clone();
        Arc::make_mut(&mut other).regions.swap(0, MAX_REGIONS);
        cache.dispatch(&other, |_| panic!("old row dispatched in another model"));
        assert!(cache.requested.is_empty());
        for r in model.regions.iter().take(MAX_REGIONS) {
            cache.ready.insert(
                r.id.clone(),
                Rendered {
                    _dir: tempfile::tempdir().unwrap(),
                    region: r.clone(),
                    last: cache.frame,
                },
            );
            cache.bytes += pcm_bytes(r);
        }
        cache.requested.push(MAX_REGIONS);
        cache.dispatch(&model, |_| panic!("visible waveform evicted"));
        assert_eq!(cache.ready.len(), MAX_REGIONS);
        assert!(cache.requested.is_empty());
        cache.frame += 1;
        cache.requested.push(MAX_REGIONS);
        cache.dispatch(&model, |_| true);
        assert_eq!(cache.ready.len(), MAX_REGIONS - 1);
        assert!(cache.pending.is_some());
    }
}
