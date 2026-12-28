// SPDX-License-Identifier: GPL-3.0-or-later
//! EDIT-01. Confirm the captured selection. Cancel by default.
use super::*;

pub(super) struct Dialog {
    ids: Vec<String>,
    names: String,
    yes: bool,
}

impl Dialog {
    pub(super) fn status(&self) -> Value {
        json!({"tracks":self.ids,"confirm":self.yes})
    }
    pub(super) fn render(&self, v: &Live, cx: &Context<Live>) -> Div {
        let prompt = if self.ids.len() == 1 {
            crate::i18n::message("Удалить «{}» из сессии?", &[format_args!("{}", self.names)])
        } else {
            crate::i18n::message(
                "Удалить выбранные дорожки и шины ({})?",
                &[format_args!("{}", self.ids.len())],
            )
        };
        let offset = v.dialog_offset(450., 150., true);
        let dialog = stack()
            .relative()
            .left(offset.x)
            .top(offset.y)
            .when(v.cinema(), |b| {
                b.child(v.dialog_title(
                    cx,
                    crate::tr("Удаление дорожек и шин"),
                    |v| v.removing = None,
                ))
            })
            .p(px(12.))
            .gap(px(7.))
            .w(px(450.))
            .bg(dialog_style::raised(BAR))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(label(prompt, INK).truncate().text_size(px(14.)))
            .when(self.ids.len() > 1, |b| {
                b.child(label(self.names.clone(), MUTED).truncate())
            })
            .child(
                label(
                    crate::tr("Файлы останутся на диске. Плейлисты перейдут в неиспользуемые."),
                    INK,
                )
                .text_size(px(12.)),
            )
            .child(label(
                crate::tr("Ctrl+Z вернёт дорожки до закрытия сессии."),
                MUTED,
            ))
            .child(
                pack()
                    .child(div().flex_1())
                    .child(tool(
                        cx,
                        "keep-tracks",
                        crate::tr("Нет, ничего не делать"),
                        !self.yes,
                        |v, _, _| v.removing = None,
                    ))
                    .child(
                        tool(
                            cx,
                            "remove-tracks",
                            crate::tr("Да, удалить"),
                            false,
                            |v, _, _| v.submit_remove(),
                        )
                        .when(self.yes, |b| b.bg(rgb(0x9a3838)).text_color(rgb(0xffffff))),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    cx.stop_propagation();
                    v.removing = None;
                    cx.notify()
                }),
            )
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .bg(dialog_style::scrim(0))
            .child(dialog)
    }
}

impl Live {
    pub(super) fn switch_route(&mut self, id: &str) {
        let Some(s) = self.state.as_ref() else { return };
        let Some(r) = s.music.console.iter().find(|r| r.id == id && !r.master) else {
            return;
        };
        self.send(Action::Console(
            json!({"op":"console.active","route":id,"enabled":!r.active}),
        ));
    }
    pub(super) fn open_remove(&mut self, clicked: Option<&str>) {
        let Some(s) = self.state.as_ref() else { return };
        self.menu = None;
        self.floating = None;
        if self.arming || self.waiting || s.punch.is_some() || !s.snap.session.transport.stopped {
            self.status = crate::tr("Остановите транспорт перед удалением").into();
            return;
        }
        let mut ids = self.marked_lanes();
        if let Some(id) = clicked
            && !ids.iter().any(|k| k == id)
        {
            ids = vec![id.to_owned()];
        }
        let mut names = Vec::new();
        for r in &s.music.console {
            if ids.contains(&r.id) && !r.master {
                names.push(r.name.as_str());
            }
        }
        if ids.is_empty() || ids.len() > 16 || ids.len() != names.len() {
            self.status = crate::tr("Выберите до 16 дорожек или шин без мастера").into();
            return;
        }
        let names = names.join(", ");
        self.reset_modal();
        self.removing = Some(Dialog {
            ids,
            names,
            yes: false,
        });
    }
    fn submit_remove(&mut self) {
        if self.waiting || self.failed || self.offline {
            return;
        }
        let Some(d) = self.removing.take() else {
            return;
        };
        self.send(Action::Console(
            json!({"op":"console.remove_tracks","tracks":d.ids}),
        ));
    }
    pub(super) fn remove_key(&mut self, k: &Keystroke) -> bool {
        let Some(d) = self.removing.as_mut() else {
            return false;
        };
        match k.key.as_str() {
            "tab" => d.yes = !d.yes,
            "left" => d.yes = false,
            "right" => d.yes = true,
            "enter" | "return" if d.yes => self.submit_remove(),
            "escape" | "enter" | "return" => self.removing = None,
            _ => {}
        }
        true
    }
}
