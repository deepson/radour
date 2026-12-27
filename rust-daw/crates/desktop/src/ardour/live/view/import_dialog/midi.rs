// SPDX-License-Identifier: GPL-3.0-or-later
//! A path may be replaced even when its spelling is unchanged. Tie the
//! summary to a request instance rather than just the selected file name.
use super::*;
use std::sync::Weak;

fn summary(path: &std::path::Path) -> String {
    midi_info(path)
        .map(|p| {
            let used = (0..16)
                .filter(|i| p.channels & (1 << i) != 0)
                .map(|i| (i + 1).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let tempo = p
                .tempo_us
                .map(|t| format!("    ·    {:.1} BPM", 60_000_000. / f64::from(t)))
                .unwrap_or_default();
            let meter = p
                .meter
                .map(|(n, d)| format!(" · {n}/{d}"))
                .unwrap_or_default();
            let tempo = if p.tempos > 1 || p.meters > 1 {
                format!(
                    "{tempo}{meter} · смен темпа {}, размера {}",
                    p.tempos.saturating_sub(1),
                    p.meters.saturating_sub(1)
                )
            } else {
                format!("{tempo}{meter}")
            };
            format!(
                "MIDI {} · Дорожек {} · Каналы {} · {} PPQN{}",
                p.format, p.tracks, used, p.ppqn, tempo
            )
        })
        .unwrap_or_else(|e| e.to_string())
}

impl Dialog {
    pub(super) fn plan_midi(&mut self) -> Option<Weak<PathBuf>> {
        let path = self
            .choices
            .get(self.cursor)
            .filter(|p| midi_path(p) && self.midi());
        if self.inspected.as_deref() != path {
            self.inspected = path.cloned().map(Arc::new);
            self.summary.clear();
        }
        if self.inspecting.is_none() && self.summary.is_empty() {
            self.inspected.as_ref().map(Arc::downgrade)
        } else {
            None
        }
    }

    pub(super) fn finish_midi(&mut self, result: Option<(Arc<PathBuf>, String)>) {
        self.inspecting = None;
        if let Some((request, text)) = result
            && self
                .inspected
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, &request))
        {
            self.summary = text;
        }
    }
}

impl Live {
    pub(super) fn refresh_midi(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.import_dialog else {
            return;
        };
        let Some(request) = d.plan_midi() else { return };
        let token = d.token.clone();
        let job = jobs::MIDI.run(cx, request, |path| summary(path));
        d.inspecting = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(d) = &mut v.import_dialog
                    && Arc::ptr_eq(&d.token, &token)
                {
                    d.finish_midi(result);
                    v.refresh_midi(cx);
                    cx.notify();
                }
            });
        }));
    }
}
