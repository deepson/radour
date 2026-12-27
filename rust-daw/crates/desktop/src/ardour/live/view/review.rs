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

fn picture(film: &Value, sample: i64, rate: u32) -> Option<Value> {
    let pos = u64::try_from(sample).ok()?;
    if pos >= film["end"].as_u64()? || film["rate"].as_u64()? != u64::from(rate) {
        return None;
    }
    let scale = film["ticks_per_second"].as_u64().filter(|n| *n > 0)?;
    let period = film["frame_ticks"].as_u64()?;
    // Last absolute frame boundary whose nearest audio sample is <= pos.
    // The strict half-sample edge avoids attributing the previous sample to
    // the next picture at 30000/1001 fps. Don't accumulate rounded durations.
    let top = (u128::from(pos) * 2 + 1)
        .checked_mul(u128::from(scale))?
        .checked_sub(1)?;
    let unit = u128::from(period) * 2 * u128::from(rate);
    let frame = u64::try_from(top.checked_div(unit)?).ok()?;
    let ticks = frame.checked_mul(period)?;
    let items = film["video"].as_array()?;
    let index = items.partition_point(|c| c["start"].as_u64().is_some_and(|t| t <= pos));
    let clip = items.get(index.checked_sub(1)?)?;
    if pos >= clip["end"].as_u64()? {
        return None;
    }
    let delta = ticks.checked_sub(clip["ticks"].as_u64()?)?;
    if delta >= clip["duration_ticks"].as_u64()? {
        return None;
    }
    let source_ticks = clip["in_ticks"].as_u64()?.checked_add(delta)?;
    Some(
        json!({"frame":frame,"frame_ticks":period,"ticks_per_second":scale,
                "insert":clip["id"],"source":clip["source"],"source_ticks":source_ticks}),
    )
}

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

#[cfg(test)]
mod tests {
    use super::{json, picture};

    #[test]
    fn exact_edges_offsets_and_cut_end() {
        let unit = 8_475_667_200u64;
        let film = json!({"rate":48000,"ticks_per_second":254016000000u64,"frame_ticks":unit,
        "end":8008,"video":[
            {"id":1,"source":10,"start":0,"end":3203,"ticks":0,"in_ticks":unit*7,"duration_ticks":unit*2},
            {"id":2,"source":11,"start":3203,"end":8008,"ticks":unit*2,"in_ticks":unit*12,"duration_ticks":unit*3}
        ]});
        for (frame, at) in [0, 1602, 3203, 4805, 6406].into_iter().enumerate() {
            let row = picture(&film, at, 48000).unwrap();
            assert_eq!(row["frame"], frame);
            if frame > 0 {
                assert_eq!(picture(&film, at - 1, 48000).unwrap()["frame"], frame - 1);
            }
            assert_eq!(row["insert"], if frame < 2 { 1 } else { 2 });
            let offset = if frame < 2 { 7 } else { 10 };
            assert_eq!(row["source_ticks"], unit * (frame as u64 + offset));
        }
        assert!(picture(&film, -1, 48000).is_none());
        assert!(picture(&film, 0, 44100).is_none());
        assert!(picture(&film, 8008, 48000).is_none());
        let mut broken = film;
        broken["frame_ticks"] = json!(0);
        assert!(picture(&broken, 0, 48000).is_none());
    }
}
