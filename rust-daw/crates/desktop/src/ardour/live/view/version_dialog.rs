// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

pub(super) struct Dialog {
    name: String,
    selected: bool,
    activate: bool,
}
impl Dialog {
    pub fn status(&self) -> Value {
        json!({"name":self.name,"selected":self.selected,"activate":self.activate})
    }
    pub fn draw(&self, v: &Live, s: &State, cx: &Context<Live>) -> Div {
        let error = s.check_name(&self.name).err();
        let action = if self.activate {
            crate::tr("Продолжить в новом снимке")
        } else {
            crate::tr("Остаться в текущем снимке")
        };
        let note = error.map(str::to_owned).unwrap_or_else(|| {
            crate::i18n::message(
                "{action}   ·   Сейчас {}",
                &[
                    format_args!("{action}"),
                    format_args!("{}", s.active_version()),
                ],
            )
        });
        let mut name = field(if self.selected {
            self.name.clone()
        } else {
            format!("{}│", self.name)
        })
        .flex_1()
        .min_w_0()
        .px_1()
        .justify_start()
        .truncate()
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|v, _, _, cx| {
                if let Some(d) = v.version_dialog.as_mut() {
                    d.selected = false;
                }
                cx.notify()
            }),
        );
        if self.selected {
            name = name.bg(dialog_style::selected(0x447f98));
        }
        let panel = stack()
            .relative()
            .left(v.modal_shift.x)
            .top(v.modal_shift.y)
            .child(v.dialog_title(cx, crate::tr("Снимок сессии"), |v| {
                v.version_dialog = None
            }))
            .p_2()
            .gap_1()
            .w(px(408.))
            .rounded(px(4.))
            .when_some(dialog_style::current(), |b, _| b.rounded(px(7.)))
            .shadow_lg()
            .bg(dialog_style::raised(BAR))
            .border_1()
            .border_color(dialog_style::edge(BLACK))
            .child(
                pack()
                    .child(label(crate::tr("Название нового снимка"), INK))
                    .child(name),
            )
            .child(
                label(note, if error.is_some() { GOLD } else { MUTED })
                    .truncate()
                    .text_size(px(11.)),
            )
            .child(
                pack()
                    .justify_end()
                    .child(tool(
                        cx,
                        "version-cancel",
                        crate::tr("Отмена"),
                        false,
                        |v, _, _| v.version_dialog = None,
                    ))
                    .child(tool(
                        cx,
                        "version-save",
                        crate::tr("Сохранить"),
                        error.is_none(),
                        |v, _, _| v.save_version(),
                    )),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(dialog_style::scrim(0x00000040))
            .child(panel)
    }
}
impl Live {
    pub(super) fn open_version(&mut self, activate: bool) {
        let Some(s) = self.state.as_ref() else { return };
        if self.waiting || self.adjusting.is_some() {
            return;
        }
        let name = (1..)
            .map(|i| crate::i18n::message("Снимок {i}", &[format_args!("{i}")]))
            .find(|n| !s.versions.contains(n))
            .unwrap();
        self.dismiss_menu();
        self.reset_modal();
        self.version_dialog = Some(Dialog {
            name,
            selected: true,
            activate,
        });
    }
    fn save_version(&mut self) {
        if self.waiting {
            return;
        }
        let (Some(s), Some(d)) = (self.state.as_ref(), self.version_dialog.as_ref()) else {
            return;
        };
        if s.check_name(&d.name).is_err() {
            return;
        }
        let cmd = Action::Branch(d.name.clone(), d.activate);
        self.version_dialog = None;
        self.send(cmd);
    }
    pub(super) fn version_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.version_dialog.as_mut() else {
            return false;
        };
        match k.key.as_str() {
            "escape" => self.version_dialog = None,
            "return" | "enter" => self.save_version(),
            _ => edit_name(&mut d.name, &mut d.selected, k, cx),
        }
        true
    }
}
pub(super) fn edit_name(
    name: &mut String,
    selected: &mut bool,
    k: &Keystroke,
    cx: &mut Context<Live>,
) {
    let ctrl = k.modifiers.control || k.modifiers.platform;
    let key = k.key.as_str();
    match key {
        "a" | "ф" if ctrl => *selected = true,
        "backspace" | "delete" => {
            if *selected || ctrl {
                name.clear()
            } else {
                name.pop();
            }
            *selected = false;
        }
        "end" | "right" => *selected = false,
        _ => {
            let text = if ctrl && matches!(key, "v" | "м") {
                cx.read_from_clipboard().and_then(|i| i.text())
            } else if ctrl || k.modifiers.alt {
                None
            } else if key == "space" {
                Some(" ".into())
            } else {
                k.key_char
                    .clone()
                    .or_else(|| (key.chars().count() == 1).then(|| key.into()))
            };
            if let Some(text) = text {
                if *selected {
                    name.clear();
                    *selected = false;
                }
                name.extend(
                    text.chars()
                        .filter(|c| !c.is_control())
                        .take(81usize.saturating_sub(name.chars().count())),
                );
            }
        }
    }
}
