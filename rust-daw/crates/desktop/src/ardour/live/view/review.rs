// SPDX-License-Identifier: GPL-3.0-or-later
//! One read of the UI state. No engine request, frame decode or disk access.
//! Frame coordinates describe the edit, never a promise about a decoded image.
use super::super::cues::Sheet;
use super::{Live, State};
use serde_json::{Value, json};

const LIMIT: usize = 256;
const ACTIVE: usize = 32;

fn dialogue(cues: &Sheet, here: i64) -> Value {
    let item = |n: usize| {
        let (start, end, locate) = cues.bounds(n);
        json!({"index":n,"start":start,"end":end,"locate":locate})
    };
    let mut active = cues.window(here, here.saturating_add(1)).filter(|&n| {
        let (a, b, _) = cues.bounds(n);
        a <= here && here < b
    });
    let matching = active.by_ref().take(ACTIVE).map(item).collect::<Vec<_>>();
    json!({"track":cues.scope,"lead_ms":cues.lead,"total":cues.ids.len(),
        "selected":cues.selected.filter(|&n|n<cues.ids.len()).map(item),
        "active":matching,"more":active.next().is_some()})
}

use daw_lab_core::review::picture::picture;

impl Live {
    pub(super) fn review_context(&self, state: &State) -> Value {
        let session = &state.snap.session;
        let transport = &session.transport;
        let here = self.visible_head(transport.sample);
        let mut tracks = self.marked_lanes();
        tracks.retain(|id| !id.is_empty());
        let mut ranges = self.edit.spans();
        let mut regions = self.edit.objects();
        let truncated = [tracks.len(), ranges.len(), regions.len()]
            .into_iter()
            .any(|n| n > LIMIT);
        tracks.truncate(LIMIT);
        ranges.truncate(LIMIT);
        regions.truncate(LIMIT);
        json!({
            "review_token":state.note_token(),
            "project":session.uuid,"instance":state.snap.version.instance,
            "revision":state.snap.version.revision,"snapshot":state.active_version(),
            "rate":session.rate,"frame":transport.sample,"cursor":here,
            "rolling":transport.rolling,"stopped":transport.stopped,
            "busy":self.waiting || self.seeking.is_some() || self.gesture.is_some()
                || transport.adjusting || self.offline || self.failed,
            "selected":self.selected,
            "selection":{"regions":regions,"tracks":tracks,"ranges":ranges,
                         "timeline":self.edit.selection.timeline,"truncated":truncated},
            "cue_version":session.cue_version,
            "cues":state.cues.as_ref().map(|sheet|dialogue(sheet,here)),
            "picture":state.film.as_deref().and_then(|film|picture(film,here,session.rate))
        })
    }
}
