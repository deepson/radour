// SPDX-License-Identifier: GPL-3.0-or-later
//! REG-06/07. Lazy display of the isolated output of a region's own processors.
//! One worker request at a time. Never use a result across an edit or a reopen.
use super::super::{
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
    requested: Vec<Request>,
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

impl Cache {
    pub(super) fn status(&self, s: Option<&State>, p: Layout) -> Value {
        let mut status =
            json!({"enabled":!p.hide_fx_waves,"active":enabled(p),"ready":[],"skipped":{}});
        if enabled(p) && self.version.as_ref() == s.map(|s| &s.snap.version) {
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
        if enabled(p)
            && (self.version.as_ref() != Some(&s.snap.version)
                || self.block_size != s.snap.session.block_size)
        {
            *self = Self {
                version: Some(s.snap.version.clone()),
                block_size: s.snap.session.block_size,
                idle: Some(Instant::now()),
                ..Default::default()
            };
        }
    }
    pub(super) fn source(&mut self, s: &State, r: &Region) -> Option<&Region> {
        if self.version.as_ref() != Some(&s.snap.version) {
            return None;
        }
        if let Some(item) = self.ready.get_mut(&r.id) {
            item.last = self.frame;
            return Some(&item.region);
        }
        if self.pending.as_ref() != Some(&r.id)
            && !self.skipped.contains_key(&r.id)
            && self.requested.len() < MAX_REGIONS
        {
            let bytes = r.frames.saturating_mul(4 * r.channels.len() as u64);
            if !(1..=2).contains(&r.channels.len())
                || r.frames > u64::from(s.model.rate) * 30
                || bytes > 11_520_000
            {
                self.skipped.insert(r.id.clone(), "preview_limit".into());
            } else {
                self.requested.push(Request {
                    version: s.snap.version.clone(),
                    block_size: s.snap.session.block_size,
                    region: r.id.clone(),
                    frames: r.frames,
                    channels: r.channels.len(),
                });
            }
        }
        None
    }
    // Never evict a visible projection in order to draw a second one.
    // Once the user scrolls past a clip, recycle the oldest invisible file.
    fn reserve(&mut self, bytes: u64) -> bool {
        while self.ready.len() >= MAX_REGIONS || bytes > MAX_BYTES - self.bytes {
            let Some((id, _)) = self
                .ready
                .iter()
                .filter(|(_, r)| r.last != self.frame)
                .min_by_key(|(_, r)| r.last)
            else {
                return false;
            };
            let id = id.clone();
            if let Some(old) = self.ready.remove(&id) {
                self.bytes -= old.region.frames * 4 * old.region.channels.len() as u64;
            }
        }
        true
    }
    pub(super) fn accept(&mut self, reply: Reply, s: Option<&State>) {
        let Some(s) = s else { return };
        let task = reply.request;
        if self.version.as_ref() != Some(&task.version)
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
            .model
            .regions
            .iter()
            .find(|r| r.id == task.region)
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
            || cache.version.as_ref() != s.map(|s| &s.snap.version)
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
        if cache.pending.is_none()
            && cache.idle.is_some_and(|t| t.elapsed() >= IDLE)
            && let Some(task) = cache.requested.first().cloned()
            && cache.reserve(task.frames * 4 * task.channels as u64)
            && self.tx.try_send(Action::FxWave(task.clone())).is_ok()
        {
            cache.pending = Some(task.region.clone());
            cache.requested.clear();
        }
    }
}
