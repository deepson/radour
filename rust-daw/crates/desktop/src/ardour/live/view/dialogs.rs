// SPDX-License-Identifier: GPL-3.0-or-later
//! Transient UI only. These commands do not execute the dialog's default action.
use super::*;

impl Live {
    pub(super) fn dialog_name(&self) -> Option<&'static str> {
        if self.installer.open {
            return Some("windows_vst");
        }
        if self.preferences.is_some() {
            return Some("preferences");
        }
        if self.channels.is_some() {
            return Some("add_tracks");
        }
        if self.import_dialog.is_some() {
            return Some("import");
        }
        if self.settings.is_some() {
            return Some("session_settings");
        }
        if self.export_dialog.is_some() {
            return Some("export");
        }
        if self.review_panel.is_some() {
            return Some("review");
        }
        if self.cue_text.is_some() {
            return Some("cue_text");
        }
        if self.version_dialog.is_some() {
            return Some("snapshot");
        }
        self.session_dialog.as_ref().map(|d| d.page_name())
    }

    pub(super) fn set_dialog(
        &mut self,
        a: &Value,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let name = a["name"].as_str().ok_or(crate::tr("Имя диалога"))?;
        let visible = a["visible"].as_bool().ok_or(crate::tr("Видимость"))?;
        let active = self.dialog_name();
        if self.state.is_none() || self.closing || self.failed || self.offline {
            return Err(crate::tr("Сессия недоступна").into());
        }
        if (active == Some(name) && visible) || (!visible && active.is_none()) {
            return self.workspace("workspace.status", json!({}));
        }
        if active.is_some_and(|open| open != name)
            || self.gesture.is_some()
            || self.adjusting.is_some()
            || self.chain_queue.is_some()
            || self.manager.is_some()
            || self.duplicate.is_some()
            || self.removing.is_some()
            || self.numeric.is_some()
            || self.floating.is_some()
            || self.modal_grab.is_some()
        {
            return Err(crate::tr("Сначала завершите действие или закройте другой диалог").into());
        }
        if visible {
            self.dismiss_menu();
            match name {
                "review" => self.open_notes(),
                "preferences" => self.show_preferences(0),
                "session_settings" => self.open_settings(),
                "add_tracks" => self.add_channels(None),
                "recent" => self.startup(0, cx),
                "open_session" => self.startup(1, cx),
                "new_session" => self.startup(2, cx),
                "snapshot" => self.open_version(false),
                "import" => self.open_import(cx),
                "export" => self.open_export(0),
                "windows_vst" => self.windows_vst(),
                _ => return Err(crate::tr("Неизвестный диалог").into()),
            }
            if self.dialog_name() != Some(name) {
                return Err(crate::tr("Диалог сейчас недоступен").into());
            }
        } else {
            // In particular, never turn a remote hide request into export cancellation.
            if self.waiting
                || self
                    .state
                    .as_ref()
                    .is_some_and(|s| s.snap.session.transport.exporting())
            {
                return Err(crate::tr("Дождитесь завершения операции").into());
            }
            match name {
                "review" => self.close_notes(),
                "preferences" => self.preferences = None,
                "session_settings" => self.settings = None,
                "add_tracks" => self.channels = None,
                "recent" | "open_session" | "new_session" => self.session_dialog = None,
                "snapshot" => self.version_dialog = None,
                "import" => self.import_dialog = None,
                "export" => self.export_dialog = None,
                "windows_vst" => self.hide_installer(),
                _ => return Err(crate::tr("Неизвестный диалог").into()),
            }
            self.reset_modal();
        }
        cx.notify();
        self.workspace("workspace.status", json!({}))
    }
}
