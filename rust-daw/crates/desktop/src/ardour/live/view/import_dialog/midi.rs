// SPDX-License-Identifier: GPL-3.0-or-later
//! A path may be replaced even when its spelling is unchanged. Tie the
//! summary to a request instance rather than just the selected file name.
use super::*;
use std::sync::Weak;

fn summary(p: daw_lab_core::midi::SmfInfo) -> String {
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
        crate::i18n::message(
            "{tempo}{meter} · смен темпа {}, размера {}",
            &[
                format_args!("{tempo}"),
                format_args!("{meter}"),
                format_args!("{}", p.tempos.saturating_sub(1)),
                format_args!("{}", p.meters.saturating_sub(1)),
            ],
        )
    } else {
        format!("{tempo}{meter}")
    };
    crate::i18n::message(
        "MIDI {} · Дорожек {} · Каналы {} · {} PPQN{}",
        &[
            format_args!("{}", p.format),
            format_args!("{}", p.tracks),
            format_args!("{}", used),
            format_args!("{}", p.ppqn),
            format_args!("{}", tempo),
        ],
    )
}

type Answer = (Arc<PathBuf>, Result<MidiPreview, String>);

impl Dialog {
    pub(super) fn forget_midi(&mut self, index: usize) {
        let path = &self.choices[index];
        self.midi_views.retain(|p| &p.path != path);
        if self.inspected.as_deref() == Some(path) {
            self.inspected = None;
            self.summary.clear();
        }
    }

    pub(super) fn chosen_midi(&self, files: &[PathBuf]) -> Vec<Arc<MidiPreview>> {
        self.midi_views
            .iter()
            .filter(|p| files.contains(&p.path))
            .cloned()
            .collect()
    }

    pub(super) fn plan_midi(&mut self) -> Option<Weak<PathBuf>> {
        let path = self
            .choices
            .get(self.cursor)
            .filter(|p| midi_path(p) && self.midi());
        if self.inspected.as_deref() != path {
            self.inspected = path.cloned().map(Arc::new);
            // Keep at most the checked files plus the highlighted item.
            // Revisiting a checked row reuses its exact inspected version.
            self.midi_views
                .retain(|p| self.checked.iter().any(|&i| self.choices[i] == p.path));
            self.summary = self
                .midi_views
                .iter()
                .find(|p| Some(&p.path) == path)
                .map(|p| summary(p.info))
                .unwrap_or_default();
        }
        if self.inspecting.is_none() && self.summary.is_empty() {
            self.inspected.as_ref().map(Arc::downgrade)
        } else {
            None
        }
    }

    pub(super) fn finish_midi(&mut self, result: Option<Answer>) {
        self.inspecting = None;
        if let Some((request, outcome)) = result
            && self
                .inspected
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, &request))
        {
            self.summary = match outcome {
                Ok(view) => {
                    let text = summary(view.info);
                    self.midi_views.push(Arc::new(view));
                    text
                }
                Err(message) => message,
            };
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
        let job = jobs::MIDI.run(cx, request, |path| {
            midi_info(path).map_err(|e| e.to_string())
        });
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
