// SPDX-License-Identifier: GPL-3.0-or-later
//! TIME-09 / EDIT-10. Arrangement boundaries follow Locations::section_at
//! and gtk2_ardour/editor_markers.cc at Ardour 22ed8656.
use super::*;

pub(super) const CUE_NAMES: [&str; 16] = [
    "Cue A", "Cue B", "Cue C", "Cue D", "Cue E", "Cue F", "Cue G", "Cue H", "Cue I", "Cue J",
    "Cue K", "Cue L", "Cue M", "Cue N", "Cue O", "Cue P",
];

pub(super) fn family(row: &str) -> Option<MarkerKind> {
    use MarkerKind::*;
    Some(match row {
        "ranges" => Range,
        "positions" => Position,
        "sections" => Section,
        "cd_marks" => Cd,
        "cue_marks" => Cue,
        _ => return None,
    })
}

pub(super) fn interval(music: &Music, at: i64) -> Option<(i64, i64)> {
    let mut before = None;
    let mut after = None;
    for m in music
        .markers
        .iter()
        .filter(|m| m.kind == MarkerKind::Section)
    {
        if m.frame <= at {
            before = Some(before.map_or(m.frame, |a: i64| a.max(m.frame)));
        } else {
            after = Some(after.map_or(m.frame, |a: i64| a.min(m.frame)));
        }
    }
    before.zip(after)
}

impl Live {
    pub(super) fn new_location(
        &mut self,
        at: i64,
        kind: MarkerKind,
        point: Point<Pixels>,
        cue: Option<i32>,
    ) {
        use MarkerKind::*;
        let (row, op, stem) = match kind {
            Position | Range => return self.begin_add(at, kind == Range, point),
            Section => ("sections", "location.section", "section"),
            Cd => ("cd_marks", "location.cd", "CD "),
            Cue if cue.is_none() => {
                return self.float_at(Popup::Launcher(at), point, String::new());
            }
            Cue => ("cue_marks", "location.cue", "Cue "),
        };
        let Some(s) = self.state.as_ref() else { return };
        if s.music
            .markers
            .iter()
            .any(|m| m.kind == kind && m.frame == at)
        {
            self.status = crate::tr("В этом месте уже есть такая метка").into();
            return;
        }
        let name = if let Some(cue) = cue {
            CUE_NAMES
                .get(cue as usize)
                .copied()
                .unwrap_or("Stop Cue")
                .to_string()
        } else {
            let names = s
                .music
                .markers
                .iter()
                .map(|m| m.name.as_str())
                .collect::<HashSet<_>>();
            (1..=names.len() + 1)
                .map(|i| format!("{stem}{i}"))
                .find(|n| !names.contains(n.as_str()))
                .unwrap_or_default()
        };
        let mut edit = json!({"op":op,"start":at,"name":name});
        if let Some(cue) = cue {
            edit["cue"] = json!(cue)
        }
        let revision = s.snap.version.revision;
        if !self.views.current.timing.visible(row) {
            self.change(|p| p.timing.set(row, true))
        }
        if self.waiting && self.seeking == Some(at) {
            self.marker_after_seek.0 = Some((revision, edit));
        } else {
            self.send(Action::Music(edit))
        }
    }

    pub(super) fn section_bands(
        &self,
        music: &Music,
        mut row: Div,
        scale: Scale,
        bands: &mut std::collections::BTreeMap<i64, u32>,
    ) -> Div {
        let mut bounds = music
            .markers
            .iter()
            .filter(|m| m.kind == MarkerKind::Section)
            .map(|m| self.marker_bounds(m).0)
            .collect::<Vec<_>>();
        bounds.sort_unstable();
        bounds.dedup();
        for (i, pair) in bounds.windows(2).enumerate() {
            let color = if i % 2 == 0 { 0x608db4 } else { 0x577da2 };
            bands.insert(pair[0], color);
            let a = scale.x(pair[0]).max(0.);
            let b = scale.x(pair[1]).min(scale.width);
            if b <= a {
                continue;
            }
            row = row.child(
                div()
                    .absolute()
                    .left(px(a))
                    .top(px(1.))
                    .bottom(px(1.))
                    .w(px(b - a))
                    .bg(rgb(color)),
            );
        }
        row
    }
}
